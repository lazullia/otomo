//! r25: 既定では会話文を記録（--log の置き場と標準出力）に書かない。--log-text の起動の間だけ書く（docs/records/design-log-r24.md 案 D）
use std::process::Command;

const SECRET: &str = "ひみつのりんごとぶどう";

fn run(extra: &[&str]) -> (String, String) {
    let dir =
        std::env::temp_dir().join(format!("dc-logtext-{}-{}", std::process::id(), extra.len()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("log.txt");
    let mut c = Command::new(env!("CARGO_BIN_EXE_companion"));
    c.args([
        "chat",
        "--text",
        SECRET,
        "--no-llm",
        "--fake",
        "--runs",
        "1",
        "--no-warm",
        "--log",
    ])
    .arg(&log)
    .args(extra);
    let o = c.output().expect("companion を動かせない");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let file = std::fs::read_to_string(&log).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (file, String::from_utf8_lossy(&o.stdout).into_owned())
}

#[test]
fn default_log_has_no_conversation_text() {
    let (file, out) = run(&[]);
    assert!(!file.contains(SECRET) && !out.contains(SECRET), "{file}");
    assert!(!file.contains("ひみつ"), "{file}");
    assert!(file.lines().next().unwrap().contains("会話文は記録しない"));
    assert!(file.contains(&format!("（{} 字）", SECRET.chars().count())));
}

#[test]
fn log_text_writes_conversation_and_says_so_first() {
    let (file, out) = run(&["--log-text"]);
    assert!(file.contains(SECRET) && out.contains(SECRET), "{file}");
    assert!(file.lines().next().unwrap().contains("会話文を記録中"));
}

#[test]
fn said_shows_only_length_by_default() {
    assert_eq!(desk_companion_app::run::said("あいう", false), "（3 字）");
    assert_eq!(desk_companion_app::run::said("あいう", true), "「あいう」");
}
