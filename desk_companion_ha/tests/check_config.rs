//! r41: `ha-bridge --check-config` はつながず、トークンを読まず、終了コードだけを返す。
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_ha-bridge"))
}

fn check(path: &str) -> std::process::Output {
    bin()
        .args(["--check-config", path])
        .output()
        .expect("ha-bridge を起動できない")
}

#[test]
fn examples_exit_0_and_print_no_secret() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = [
        root.join("ha-bridge.example.json"),
        root.join("../examples/ha-rules/minimal.json"),
        root.join("../examples/ha-rules/all-rules.json"),
        root.join("../examples/ha-rules/night-friendly.json"),
        root.join("../examples/ha-rules/test-clock.json"),
        root.join("../examples/ha-rules/room-air.json"),
    ];
    for p in files {
        let out = check(p.to_str().unwrap());
        let text = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{}: {text}{err}", p.display());
        assert!(text.contains("エラー 0、警告 0"), "{text}");
        assert!(err.is_empty(), "{err}");
        assert!(!text.contains("dummy-secret"));
    }
}

#[test]
fn typo_is_warning_exit_0_and_bad_range_is_exit_2() {
    let dir = std::env::temp_dir();
    let warn = dir.join("ha-bridge-check-warn.json");
    let bad = dir.join("ha-bridge-check-bad.json");
    std::fs::write(
        &warn,
        r#"{"url":"ws://h:8123/api/websocket","socket":"/tmp/x.sock","rules":[],"ruls":1,"_comment":"ok"}"#,
    )
    .unwrap();
    std::fs::write(
        &bad,
        r#"{"url":"ws://h:8123/api/websocket","socket":"/tmp/x.sock","utc_offset_min":900,"rules":[]}"#,
    )
    .unwrap();
    let w = check(warn.to_str().unwrap());
    let text = String::from_utf8_lossy(&w.stdout);
    assert!(w.status.success(), "{text}");
    assert!(text.contains("警告 1"), "{text}");
    assert!(text.contains("知らない鍵 ruls"), "{text}");
    let b = check(bad.to_str().unwrap());
    assert_eq!(b.status.code(), Some(2));
    let text = String::from_utf8_lossy(&b.stdout);
    assert!(text.contains("utc_offset_min"), "{text}");
    let _ = std::fs::remove_file(warn);
    let _ = std::fs::remove_file(bad);
}
