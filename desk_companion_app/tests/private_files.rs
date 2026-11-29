//! r106: 会話文・個人の情報が入りうるファイルを 0600 で作る（umask に任せない）。
//! live の記録（Logger）・読んだ印（inbox）・`open_private`。記憶（memory）は r47 から 0600（tests/memory.rs など）。
#![cfg(unix)]
use desk_companion_app::inbox::Inbox;
use desk_companion_app::run::{open_private, Logger};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dc-private-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn logger_creates_0600_and_tightens_old_file() {
    let d = dir("log");
    let p = d.join("live-1110-0000.log");
    let mut l = Logger::new(Some(&p), Instant::now());
    l.line("聞き取った: （5 字）".into());
    drop(l);
    assert_eq!(mode(&p), 0o600);
    assert!(std::fs::read_to_string(&p).unwrap().contains("聞き取った"));
    // r105 までに 0644 で作られたファイルを同じ名前で開き直すと、空にして 0600 に締める
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mut l = Logger::new(Some(&p), Instant::now());
    l.line("二度目".into());
    drop(l);
    assert_eq!(mode(&p), 0o600);
    let t = std::fs::read_to_string(&p).unwrap();
    assert!(t.contains("二度目") && !t.contains("聞き取った"), "{t}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn open_private_append_keeps_content() {
    let d = dir("append");
    let p = d.join("a.txt");
    std::fs::write(&p, "一\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o664)).unwrap();
    std::io::Write::write_all(&mut open_private(&p, true).unwrap(), "二\n".as_bytes()).unwrap();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "一\n二\n");
    assert_eq!(mode(&p), 0o600);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn inbox_read_marks_are_0600() {
    let d = dir("inbox");
    let st = d.join("state").join("inbox-read.tsv");
    std::fs::write(d.join("01-a.json"), r#"{"title":"いつもの"}"#).unwrap();
    let mut ib = Inbox::open(&d, &st);
    ib.mark_at("01-a", "spoken", None, 1_793_772_000);
    assert_eq!(mode(&st), 0o600);
    // 片付けで書き直しても 0600（30 日より前で置き場に無い行を除く）
    std::fs::remove_file(d.join("01-a.json")).unwrap();
    std::fs::set_permissions(&st, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(ib.prune_at(1_793_772_000 + 40 * 86_400, false).unwrap(), 1);
    assert_eq!(mode(&st), 0o600);
    let _ = std::fs::remove_dir_all(&d);
}
