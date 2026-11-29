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
            "state_dir={}",
            s.state_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
        );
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
