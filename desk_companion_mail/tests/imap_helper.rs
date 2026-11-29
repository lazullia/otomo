//! 2026-11-11: python の取り口（src/imap_helper.py）を偽の imaplib で確かめる（tests/imap_helper_test.py。ネットワークに出ない）。
//! /usr/bin/python3 が無ければ飛ばす。
use std::path::Path;
use std::process::Command;

#[test]
fn helper_is_read_only_and_answers_like_curl() {
    let py = Path::new("/usr/bin/python3");
    if !py.exists() {
        eprintln!("python3 が無いので飛ばす");
        return;
    }
    let t = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/imap_helper_test.py");
    let o = Command::new(py).arg("-I").arg(&t).output().unwrap();
    assert!(
        o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "ok",
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}
