//! r56: `ha-bridge --dry-run` はつながず、トークンを読まず、本体へ送らない。台本を通して種類と値だけを出す。
use std::os::unix::net::UnixListener;
use std::process::Command;

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("ha-dry-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn dry_run_replays_without_network_token_or_socket() {
    let d = tmp("replay");
    let sock = d.join("ext.sock");
    let l = UnixListener::bind(&sock).unwrap();
    l.set_nonblocking(true).unwrap();
    // 接続先は使われない（つなげばエラーになる架空の名前）。token_file も無い場所
    let cfg = std::fs::read_to_string(root().join("ha_mock/bridge-test.json"))
        .unwrap()
        .replace("127.0.0.1:18123", "ha-private-dummy.example.invalid:8123")
        .replace(
            "（test_integration.py が作業フォルダのパスに置き換える）",
            &format!(
                "{}\",\"token_file\":\"/nonexistent/ha-token",
                sock.display()
            ),
        );
    std::fs::write(d.join("c.json"), cfg).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ha-bridge"))
        .env("HA_TOKEN", "dummy-secret-token-r56")
        .args([
            "--config",
            d.join("c.json").to_str().unwrap(),
            "--dry-run",
            "--replay",
            root().join("ha_mock/script-bridge.json").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let so = String::from_utf8_lossy(&out.stdout).to_string();
    let se = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(out.status.success(), "{so}{se}");
    assert!(
        so.contains("有効なルール: 2 個（seat 1、temp_low 1）"),
        "{so}"
    );
    assert!(so.contains("出すはず: 計 4（seat 2、temp_low 2）"), "{so}");
    assert!(so.contains("\tcold\ttemp_low\t17.5"), "{so}");
    for bad in ["dummy-secret", "private-dummy", "/nonexistent", "おかえり"] {
        assert!(!so.contains(bad) && !se.contains(bad), "{bad}: {so}{se}");
    }
    assert!(l.accept().is_err(), "本体へは送らない");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn dry_run_without_replay_and_bad_config() {
    let ex = root().join("desk_companion_ha/ha-bridge.example.json");
    let out = Command::new(env!("CARGO_BIN_EXE_ha-bridge"))
        .env_remove("HA_TOKEN")
        .args(["--config", ex.to_str().unwrap(), "--dry-run"])
        .output()
        .unwrap();
    let so = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{so}");
    // 例は全部 enabled: false
    assert!(so.contains("有効なルール: 0 個（なし）"), "{so}");
    assert!(so.contains("つないでいない"), "{so}");
    // 起動が拒む設定（トークンを書いた）は dry-run でも終了 2。値は出さない
    let d = tmp("bad");
    std::fs::write(
        d.join("c.json"),
        r#"{"url":"ws://h:8123/api/websocket","socket":"/tmp/x.sock","access_token":"dummy-secret-xyz","rules":[]}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ha-bridge"))
        .args(["--config", d.join("c.json").to_str().unwrap(), "--dry-run"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!all.contains("dummy-secret"), "{all}");
    // --replay だけ（--dry-run なし）は使い方の誤り
    let out = Command::new(env!("CARGO_BIN_EXE_ha-bridge"))
        .args([
            "--config",
            ex.to_str().unwrap(),
            "--replay",
            "/nonexistent/s.json",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&d);
}
