//! `agent-notify --from claude|agy --config FILE`（hooks から呼ぶ。入力は標準入力の JSON）/
//! `agent-notify --check-config FILE`。
//! Claude Code・Gemini（agy）の確認待ちと長い作業の終わりを、本体の `--ext-events` に渡す（既定オフ。docs/agent-notify.md）。
//! hooks を止めないように、何があっても 0 で終わる（設定が無い・読めない・本体が動いていない、も黙って終わる）。
//! agy の hooks は標準出力に JSON を待つので、`--from agy` のときは `{}` を出す。
use desk_companion_task::notify::{self, Agent};
use desk_companion_task::{iso_utc, open_private, unix_now};
use std::io::{Read, Write};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (mut from, mut path, mut check) = (None, None, false);
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--from" => {
                from = a.get(i + 1).and_then(|s| Agent::parse(s));
                i += 1;
            }
            "--config" | "--check-config" => {
                check = a[i] == "--check-config";
                path = a.get(i + 1).cloned();
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    if check {
        let cfg = path
            .as_deref()
            .ok_or("設定のファイルが要る".to_string())
            .and_then(|p| std::fs::read_to_string(p).map_err(|e| format!("読めない（{}）", e.kind())))
            .and_then(|s| notify::parse(&s));
        match cfg {
            Ok(c) => {
                println!("enabled={}", c.enabled);
                println!("socket={}", c.socket.display());
                println!("state_dir={}", c.state_dir.display());
                println!(
                    "long_s={} wait_after_s={} wait_every_s={}",
                    c.long_s, c.wait_after_s, c.wait_every_s
                );
                c.skip_dirs
                    .iter()
                    .for_each(|d| println!("skip_dir={}", d.display()));
            }
            Err(e) => {
                eprintln!("agent-notify: 設定の誤り: {e}");
                std::process::exit(2);
            }
        }
        return;
    }
    if from == Some(Agent::Agy) {
        println!("{{}}");
    }
    let _ = run(from, path.as_deref());
}

fn run(from: Option<Agent>, path: Option<&str>) -> Option<()> {
    let agent = from?;
    let cfg = notify::parse(&std::fs::read_to_string(path?).ok()?).ok()?;
    if !cfg.enabled {
        return None;
    }
    let mut buf = String::new();
    std::io::stdin().take(1 << 20).read_to_string(&mut buf).ok()?;
    let input: serde_json::Value = serde_json::from_str(&buf).ok()?;
    let now = unix_now();
    let (notice, mut note) = notify::decide(&cfg, agent, &input, now);
    if let Some(n) = notice {
        let r = notify::send(&cfg.socket, &notify::event_line(&n, now));
        note.push_str(match r {
            Ok(()) => " sent=ok",
            Err(_) => " sent=fail",
        });
    }
    if let Some(p) = cfg.log_file.as_deref() {
        if let Ok(mut f) = open_private(p, true) {
            let _ = writeln!(f, "{} agent-notify {note}", iso_utc(now));
        }
    }
    Some(())
}
