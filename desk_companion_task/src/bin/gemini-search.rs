use desk_companion_task::kb;
use desk_companion_task::search::{self, Settings};
use desk_companion_task::unix_now;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let s = match Settings::from_env(|k| std::env::var(k).ok()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[gemini-search] {e}");
            std::process::exit(2);
        }
    };
    if a.first().map(String::as_str) == Some("--check") {
        match search::read_key(&s.key_file) {
            Ok(_) => println!("key=ok"),
            Err(e) => println!("key=ng {e}"),
        }
        println!("model={}", s.model);
        println!("daily_max={}", s.daily_max);
        println!("timeout_s={}", s.timeout_s);
        println!("thinking={}", s.thinking);
        println!(
            "notes_dir={}",
            s.notes_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
        );
        println!(
            "kb_dir={}",
            s.kb_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
        );
        println!(
            "state_dir={}",
            s.state_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
        );
        return;
    }
    if a.first().map(String::as_str) == Some("--kb-check") {
        let Some(d) = &s.kb_dir else {
            eprintln!("[gemini-search] GEMINI_SEARCH_KB が要る");
            std::process::exit(2);
        };
        let (es, errs) = kb::load_dir(d);
        let today = kb::today_jst(unix_now());
        let old = kb::stale(&es, &today);
        println!("entries={}", es.len());
        for e in &errs {
            println!("broken {e}");
        }
        for e in &old {
            println!("stale {}「{}」見直し {}", e.file, e.title, e.review_by);
        }
        if !errs.is_empty() || !old.is_empty() {
            std::process::exit(1);
        }
        return;
    }
    if a.first().map(String::as_str) == Some("--kb-find") {
        let Some(d) = &s.kb_dir else {
            eprintln!("[gemini-search] GEMINI_SEARCH_KB が要る");
            std::process::exit(2);
        };
        let (es, _) = kb::load_dir(d);
        let q = a[1..].join(" ");
        for h in kb::search(&es, &q, 5) {
            println!("{:.2} {}「{}」", h.score, h.entry.file, h.entry.title);
        }
        if let Some(sp) = kb::spoken(&kb::search(&es, &q, 1), &kb::today_jst(unix_now())) {
            println!("---\n{sp}");
        }
        return;
    }
    let q = a.join(" ");
    match search::run(&s, &q, unix_now()) {
        Ok(out) => println!("{out}"),
        Err(e) => {
            eprintln!("[gemini-search] {e}");
            std::process::exit(1);
        }
    }
}
