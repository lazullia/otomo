//! `versions.rs` の試験。

use super::*;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dc-ver-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    make_private_dir(&d).unwrap();
    d
}

#[test]
fn sha256_fips_180_4_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    let million = vec![b'a'; 1_000_000];
    assert_eq!(
        sha256_hex(&million),
        "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
    );
}

#[test]
fn temp_name_matching() {
    assert!(is_dc_temp_name(".2026-11-20.json.dc-1234-0.tmp"));
    assert!(is_dc_temp_name(".あなたのこと.md.dc-42-99.tmp"));
    assert!(!is_dc_temp_name("2026-11-20.json.tmp"));
    assert!(!is_dc_temp_name(".lock"));
    assert!(!is_dc_temp_name(".dc-1-0.tmp"));
    assert!(!is_dc_temp_name(".a.dc-abc-0.tmp"));
    assert!(!is_dc_temp_name(".a.dc-1-2-3.tmp"));
}

/// B-8 (1): 同じ中身は 1 つにまとまる・0600/0700・runs.jsonl に本文が入らない
#[test]
fn dedup_permissions_and_no_body_in_runs() {
    let d = tmp("b8-1");
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    let canary = "合成のひみつ本文キャナリー";
    let sha1 = v.put_object(canary.as_bytes()).unwrap();
    let sha2 = v.put_object(canary.as_bytes()).unwrap();
    assert_eq!(sha1, sha2);

    let sub = v.objects_dir().join(&sha1[..2]);
    let count = fs::read_dir(&sub).unwrap().count();
    assert_eq!(count, 1, "同じ中身は 1 ファイルだけ");

    let started = RunLine::Started {
        run: "20261121-0700-aa01".into(),
        kind: "tidy".into(),
        at: format_at(1_795_212_000, 9 * 3600),
        of: None,
    };
    let staged = RunLine::Staged {
        run: "20261121-0700-aa01".into(),
        at: format_at(1_795_212_005, 9 * 3600),
        changes: vec![Change {
            target: "summary:2026-11-20".into(),
            before: None,
            after: Some(sha1.clone()),
        }],
    };
    append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    append_durable(&v.runs_path(), &staged.to_json_line()).unwrap();

    let pins = Pins::default();
    write_verified(&v.pins_path(), pins.to_json().as_bytes(), None).unwrap();
    let arch = v.archive_dir().join("20261121-0700-aa01.jsonl");
    let item = ArchiveItem {
        text: "切り落とした合成の文".into(),
        date: "2026-11-20".into(),
        dropped_at: format_at(1_795_212_005, 9 * 3600),
        run: "20261121-0700-aa01".into(),
        list: "facts".into(),
    };
    write_verified(&arch, item.to_json_line().as_bytes(), None).unwrap();

    let runs_text = fs::read_to_string(v.runs_path()).unwrap();
    assert!(!runs_text.contains(canary), "runs.jsonl に本文を入れない");

    #[cfg(unix)]
    {
        assert_eq!(mode_of(&v.root()), Some(0o700));
        assert_eq!(mode_of(&v.objects_dir()), Some(0o700));
        assert_eq!(mode_of(&sub), Some(0o700));
        assert_eq!(mode_of(&sub.join(&sha1)), Some(0o600));
        assert_eq!(mode_of(&v.runs_path()), Some(0o600));
        assert_eq!(mode_of(&v.pins_path()), Some(0o600));
        assert_eq!(mode_of(&v.archive_dir()), Some(0o700));
        assert_eq!(mode_of(&arch), Some(0o600));
    }
    Versions::check(&d).unwrap();
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (2): fail_after が write_verified・remove_verified・append_durable を通しで数えて失敗させる
#[test]
fn fail_after_preserves_previous_state_across_all_three_ops() {
    let d = tmp("b8-2");
    let f1 = d.join("target1.json");
    let f2 = d.join("target2.json");
    let runs = d.join("runs.jsonl");

    write_verified(&f1, b"old-1", None).unwrap();
    write_verified(&f2, b"old-2", None).unwrap();
    append_durable(
        &runs,
        r#"{"run":"r0","kind":"tidy","state":"started","at":"t0"}"#,
    )
    .unwrap();

    // 1: write_verified OK, 2: write_verified 失敗（対象は前のまま、一時ファイル残らない）
    Versions::fail_after(2);
    write_verified(&f1, b"new-1", None).unwrap();
    let err = write_verified(&f1, b"bad-1", None).unwrap_err();
    assert!(matches!(err, WriteError::Io(_)));
    assert_eq!(fs::read(&f1).unwrap(), b"new-1");
    let leftover: Vec<_> = fs::read_dir(&d)
        .unwrap()
        .flatten()
        .filter(|e| is_dc_temp_name(&e.file_name().to_string_lossy()))
        .collect();
    assert!(leftover.is_empty(), "一時ファイルが残らない");

    // 1: write_verified OK, 2: append_durable OK, 3: remove_verified 失敗（消えない）
    Versions::fail_after(3);
    write_verified(&f1, b"v2", None).unwrap();
    append_durable(&runs, r#"{"run":"r0","state":"aborted","at":"t1"}"#).unwrap();
    let err = remove_verified(&f2, Some(Expect::Sha(sha256_hex(b"old-2")))).unwrap_err();
    assert!(matches!(err, WriteError::Io(_)));
    assert_eq!(fs::read(&f2).unwrap(), b"old-2");

    // 1: remove_verified OK, 2: append_durable 失敗（前の行を壊さない）
    let runs_before = fs::read(&runs).unwrap();
    Versions::fail_after(2);
    remove_verified(&f2, Some(Expect::Sha(sha256_hex(b"old-2")))).unwrap();
    assert!(!f2.exists());
    assert!(append_durable(
        &runs,
        r#"{"run":"r1","kind":"tidy","state":"started","at":"t2"}"#
    )
    .is_err());
    assert_eq!(fs::read(&runs).unwrap(), runs_before);

    // expect 不一致で Changed を返し対象を触らない
    let err = write_verified(&f1, b"x", Some(Expect::Sha(sha256_hex(b"wrong")))).unwrap_err();
    assert_eq!(err, WriteError::Changed);
    assert_eq!(fs::read(&f1).unwrap(), b"v2");
    let err = write_verified(&f1, b"x", Some(Expect::Absent)).unwrap_err();
    assert_eq!(err, WriteError::Changed);
    let err = remove_verified(&f1, Some(Expect::Sha(sha256_hex(b"wrong")))).unwrap_err();
    assert_eq!(err, WriteError::Changed);
    assert_eq!(fs::read(&f1).unwrap(), b"v2");

    Versions::fail_after(0);
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (3) & (4): 手作りの runs.jsonl と objects で手順 8 の照合・kept 保存・before:null 削除・掃除
#[test]
fn recovery_step8_matching_kept_before_null_and_sweep() {
    let d = tmp("b8-3-4");
    let vault = d.join("vault");
    make_private_dir(&vault).unwrap();
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();

    // 1) 全対象が after と一致する staged の回 → applied
    let s1_body = br#"{"date":"2026-11-01","text":"a"}"#;
    let s1_sha = v.put_object(s1_body).unwrap();
    write_verified(&d.join("summary/2026-11-01.json"), s1_body, None).unwrap();

    // 2) 途中まで書いた staged の回:
    //    - summary:2026-11-02: after が書かれている → before に戻す
    //    - summary:2026-11-03: before のまま → 何もしない
    //    - vault:あなたのこと.md: オーナーが別の中身に書き換えた → 上書きせず kept に入れる
    //    - archive:r2 (before:null): 作成済み → 消える（B-8 (4)）
    //    - summary:2026-11-04: after が書かれているが before の object が欠損 → 上書きせず kept、1 行ログ
    let s2_before = br#"{"date":"2026-11-02","text":"old"}"#;
    let s2_after = br#"{"date":"2026-11-02","text":"new"}"#;
    let s2_before_sha = v.put_object(s2_before).unwrap();
    let s2_after_sha = v.put_object(s2_after).unwrap();
    write_verified(&d.join("summary/2026-11-02.json"), s2_after, None).unwrap();

    let s3_before = br#"{"date":"2026-11-03","text":"keep"}"#;
    let s3_after = br#"{"date":"2026-11-03","text":"unwritten"}"#;
    let s3_before_sha = v.put_object(s3_before).unwrap();
    let s3_after_sha = v.put_object(s3_after).unwrap();
    write_verified(&d.join("summary/2026-11-03.json"), s3_before, None).unwrap();

    let vf_before = "元の覚え書き\n".as_bytes();
    let vf_after = "整理後の覚え書き\n".as_bytes();
    let vf_owner = "オーナーが書いた覚え書き\n".as_bytes();
    let vf_before_sha = v.put_object(vf_before).unwrap();
    let vf_after_sha = v.put_object(vf_after).unwrap();
    let vf_path = vault.join("あなたのこと.md");
    write_verified(&vf_path, vf_owner, None).unwrap();
    // 保管庫の無関係なファイルは絶対に消さない（OQ3(a)）
    let vf_other = vault.join("別メモ.md");
    write_verified(&vf_other, b"keep-me", None).unwrap();

    let arch_body = b"{\"text\":\"x\",\"date\":\"2026-11-02\",\"dropped_at\":\"t\",\"run\":\"r2\",\"list\":\"facts\"}\n";
    let arch_sha = v.put_object(arch_body).unwrap();
    let arch_path = v.archive_dir().join("r2.jsonl");
    write_verified(&arch_path, arch_body, None).unwrap();

    let s4_missing_before_sha = sha256_hex(b"missing-object");
    let s4_after = br#"{"date":"2026-11-04","text":"written"}"#;
    let s4_after_sha = v.put_object(s4_after).unwrap();
    write_verified(&d.join("summary/2026-11-04.json"), s4_after, None).unwrap();

    // 3) started のまま止まった回 + どこからも指されない孤立 object
    let orphan_sha = v.put_object(b"orphan-bytes").unwrap();
    let orphan_path = v.object_path(&orphan_sha).unwrap();
    assert!(orphan_path.exists());

    // runs.jsonl を組み立て（末尾に rolled_back の書きかけの 1 行を置く）
    let lines = [
        RunLine::Started {
            run: "r1".into(),
            kind: "tidy".into(),
            at: "2026-11-21T01:00:00+09:00".into(),
            of: None,
        },
        RunLine::Staged {
            run: "r1".into(),
            at: "2026-11-21T01:00:01+09:00".into(),
            changes: vec![
                Change {
                    target: "summary:2026-11-01".into(),
                    before: None,
                    after: Some(s1_sha),
                },
                Change {
                    target: "summary:2026-10-31".into(),
                    before: Some(s2_before_sha.clone()),
                    after: None,
                },
            ],
        },
        RunLine::Started {
            run: "r2".into(),
            kind: "dream".into(),
            at: "2026-11-21T02:00:00+09:00".into(),
            of: None,
        },
        RunLine::Staged {
            run: "r2".into(),
            at: "2026-11-21T02:00:01+09:00".into(),
            changes: vec![
                Change {
                    target: "summary:2026-11-02".into(),
                    before: Some(s2_before_sha),
                    after: Some(s2_after_sha),
                },
                Change {
                    target: "summary:2026-11-03".into(),
                    before: Some(s3_before_sha),
                    after: Some(s3_after_sha),
                },
                Change {
                    target: "vault:あなたのこと.md".into(),
                    before: Some(vf_before_sha),
                    after: Some(vf_after_sha),
                },
                Change {
                    target: "archive:r2".into(),
                    before: None,
                    after: Some(arch_sha),
                },
                Change {
                    target: "summary:2026-11-04".into(),
                    before: Some(s4_missing_before_sha),
                    after: Some(s4_after_sha),
                },
            ],
        },
        RunLine::Started {
            run: "r3".into(),
            kind: "tidy".into(),
            at: "2026-11-21T03:00:00+09:00".into(),
            of: None,
        },
    ];
    for l in &lines {
        append_durable(&v.runs_path(), &l.to_json_line()).unwrap();
    }
    // rolled_back の書きかけの最後の 1 行（改行なし）
    {
        let mut f = open_private(&v.runs_path(), true).unwrap();
        f.write_all(br#"{"run":"r2","state":"rolled_back","at":"2026-11-21T02:00:02"#)
            .unwrap();
    }

    // 残った一時ファイル（versions・summary・保管庫）と消してはいけない通常ファイル
    let tmp_ver = v.root().join(".runs.jsonl.dc-999-1.tmp");
    let tmp_sum = d.join("summary/week/.2026-W45.json.dc-999-2.tmp");
    let tmp_vault = vault.join(".あなたのこと.md.dc-999-3.tmp");
    let keep_other_tmp = d.join("summary/keep.tmp");
    write_verified(&tmp_ver, b"t", None).unwrap();
    write_verified(&tmp_sum, b"t", None).unwrap();
    write_verified(&tmp_vault, b"t", None).unwrap();
    write_verified(&keep_other_tmp, b"keep", None).unwrap();

    let _lock = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    let out = v
        .recover(Some(&vault), 1_795_215_000, 9 * 3600, &mut notes)
        .unwrap();
    assert_eq!(out, RecoverOutcome::Done);

    // r1 → applied、r2 → rolled_back、r3 → aborted
    let after_lines = read_runs(&v.runs_path()).unwrap();
    let (_, recs) = summarize_runs(&after_lines);
    assert_eq!(recs["r1"].state, RunState::Applied);
    assert_eq!(recs["r2"].state, RunState::RolledBack);
    assert_eq!(recs["r3"].state, RunState::Aborted);

    // 対象ごとの照合結果
    assert_eq!(
        fs::read(d.join("summary/2026-11-02.json")).unwrap(),
        s2_before
    );
    assert_eq!(
        fs::read(d.join("summary/2026-11-03.json")).unwrap(),
        s3_before
    );
    assert_eq!(
        fs::read(&vf_path).unwrap(),
        vf_owner,
        "オーナー編集は上書きしない"
    );
    assert_eq!(fs::read(&vf_other).unwrap(), b"keep-me");
    assert!(!arch_path.exists(), "before:null は戻すと消える");
    assert_eq!(
        fs::read(d.join("summary/2026-11-04.json")).unwrap(),
        s4_after,
        "before の object 欠損は上書きしない"
    );
    assert!(
        notes.iter().any(|n| n.contains("見つからない")),
        "{notes:?}"
    );

    // kept の版は掃除で消えない、孤立 object は消える
    let owner_sha = sha256_hex(vf_owner);
    assert_eq!(
        v.read_object(&owner_sha).unwrap().as_deref(),
        Some(vf_owner)
    );
    assert!(!orphan_path.exists(), "指されない object は消える");

    // 一時ファイル掃除
    assert!(!tmp_ver.exists());
    assert!(!tmp_sum.exists());
    assert!(!tmp_vault.exists());
    assert!(keep_other_tmp.exists(), "形の違うファイルは消さない");

    let _ = fs::remove_dir_all(&d);
}

/// 保守的な規則: state の無い行（forget 行など）があれば object の掃除を見送る
#[test]
fn conservative_skip_object_sweep_on_stateless_line() {
    let d = tmp("b8-conservative");
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    let orphan_sha = v.put_object(b"keep-orphan").unwrap();
    append_durable(
        &v.runs_path(),
        r#"{"kind":"forget","at":"2026-11-21T04:00:00+09:00","op":"op-1","id":"2026-11-01"}"#,
    )
    .unwrap();
    let _lock = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    assert_eq!(
        v.recover(None, 1_795_215_000, 9 * 3600, &mut notes)
            .unwrap(),
        RecoverOutcome::Done
    );
    assert!(v.object_path(&orphan_sha).unwrap().exists());
    assert!(notes.iter().any(|n| n.contains("見送った")), "{notes:?}");
    let _ = fs::remove_dir_all(&d);
}

/// M1: 形が未知の最後の行は捨てずに Err（ファイル不変）、改行なし・壊れた JSON の末尾は今までどおり捨てる
#[test]
fn unknown_last_run_line_errors_while_broken_tail_truncates() {
    // (a) & (b): started の後ろに未知 state の行（改行あり）→ read_runs も recover も Err、ファイル不変
    let d = tmp("m1-unknown");
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    let started = RunLine::Started {
        run: "r1".into(),
        kind: "tidy".into(),
        at: "2026-11-21T01:00:00+09:00".into(),
        of: None,
    };
    append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    append_durable(
        &v.runs_path(),
        r#"{"run":"r1","state":"reverting","at":"x"}"#,
    )
    .unwrap();
    let before_bytes = fs::read(v.runs_path()).unwrap();

    let err = read_runs(&v.runs_path()).unwrap_err();
    assert!(
        err.contains("形が未知") && err.contains("reverting"),
        "{err}"
    );

    let lock = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    let err = v
        .recover(None, 1_795_215_000, 9 * 3600, &mut notes)
        .unwrap_err();
    assert!(err.contains("形が未知"), "{err}");
    assert_eq!(
        fs::read(v.runs_path()).unwrap(),
        before_bytes,
        "切り詰めも aborted の追記もしない"
    );
    drop(lock);
    let _ = fs::remove_dir_all(&d);

    // (c-1): 改行の無い書きかけの末尾は捨てられて切り詰められる
    let d = tmp("m1-unterm");
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    {
        let mut f = open_private(&v.runs_path(), true).unwrap();
        f.write_all(br#"{"run":"r1","sta"#).unwrap();
    }
    assert_eq!(read_runs(&v.runs_path()).unwrap().len(), 1);
    let lock = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    assert_eq!(
        v.recover(None, 1_795_215_000, 9 * 3600, &mut notes)
            .unwrap(),
        RecoverOutcome::Done
    );
    let text = fs::read_to_string(v.runs_path()).unwrap();
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(!text.contains(r#"{"run":"r1","sta"#), "{text}");
    let after = read_runs(&v.runs_path()).unwrap();
    assert_eq!(after.len(), 2);
    assert!(matches!(after.last(), Some(RunLine::Aborted { run, .. }) if run == "r1"));
    drop(lock);
    let _ = fs::remove_dir_all(&d);

    // (c-2): JSON として壊れた最後の行（改行あり）も捨てられて切り詰められる
    let d = tmp("m1-badjson");
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    append_durable(&v.runs_path(), r#"{"run":"r1","broken"#).unwrap();
    assert_eq!(read_runs(&v.runs_path()).unwrap().len(), 1);
    let lock = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    assert_eq!(
        v.recover(None, 1_795_215_000, 9 * 3600, &mut notes)
            .unwrap(),
        RecoverOutcome::Done
    );
    let text = fs::read_to_string(v.runs_path()).unwrap();
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(!text.contains("broken"), "{text}");
    let after = read_runs(&v.runs_path()).unwrap();
    assert_eq!(after.len(), 2);
    assert!(matches!(after.last(), Some(RunLine::Aborted { run, .. }) if run == "r1"));
    drop(lock);
    let _ = fs::remove_dir_all(&d);
}

/// M2: staged を戻すとき、消す・上書きする前に今の中身を objects/ に取る（失敗したら触らずに Err）
#[test]
fn recover_staged_captures_current_into_objects_before_revert() {
    let unwritten_sha = sha256_hex(b"unwritten-second-target");

    // (a) before: null、after の object が無い状態で recover → ファイルは消えるが objects/<after> に残る
    let d = tmp("m2-delete");
    let vault = d.join("vault");
    make_private_dir(&vault).unwrap();
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    let after_bytes = "新しく作られた覚え書き\n".as_bytes();
    let after_sha = sha256_hex(after_bytes);
    let note_path = vault.join("n.md");
    write_verified(&note_path, after_bytes, None).unwrap();
    assert!(!v.object_path(&after_sha).unwrap().exists());

    let started = RunLine::Started {
        run: "r-m2a".into(),
        kind: "dream".into(),
        at: "2026-11-21T01:00:00+09:00".into(),
        of: None,
    };
    let staged = RunLine::Staged {
        run: "r-m2a".into(),
        at: "2026-11-21T01:00:01+09:00".into(),
        changes: vec![
            Change {
                target: "vault:n.md".into(),
                before: None,
                after: Some(after_sha.clone()),
            },
            Change {
                target: "summary:2026-11-04".into(),
                before: None,
                after: Some(unwritten_sha.clone()),
            },
        ],
    };
    append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    append_durable(&v.runs_path(), &staged.to_json_line()).unwrap();

    let lock = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    assert_eq!(
        v.recover(Some(&vault), 1_795_215_000, 9 * 3600, &mut notes)
            .unwrap(),
        RecoverOutcome::Done
    );
    assert!(!note_path.exists(), "before:null なので保管庫から消える");
    assert_eq!(
        v.read_object(&after_sha).unwrap().as_deref(),
        Some(after_bytes),
        "消す前に取った今の中身が objects に残る"
    );
    drop(lock);
    let _ = fs::remove_dir_all(&d);

    // (b) before: Some（object あり）、after の object が無い状態で recover → 上書きされるが after が objects に残る
    let d = tmp("m2-overwrite");
    let vault = d.join("vault");
    make_private_dir(&vault).unwrap();
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    let before_bytes = "前の覚え書き\n".as_bytes();
    let after_bytes = "書き換え後の覚え書き\n".as_bytes();
    let before_sha = v.put_object(before_bytes).unwrap();
    let after_sha = sha256_hex(after_bytes);
    let note_path = vault.join("n.md");
    write_verified(&note_path, after_bytes, None).unwrap();
    assert!(!v.object_path(&after_sha).unwrap().exists());

    let started = RunLine::Started {
        run: "r-m2b".into(),
        kind: "dream".into(),
        at: "2026-11-21T02:00:00+09:00".into(),
        of: None,
    };
    let staged = RunLine::Staged {
        run: "r-m2b".into(),
        at: "2026-11-21T02:00:01+09:00".into(),
        changes: vec![
            Change {
                target: "vault:n.md".into(),
                before: Some(before_sha),
                after: Some(after_sha.clone()),
            },
            Change {
                target: "summary:2026-11-04".into(),
                before: None,
                after: Some(unwritten_sha.clone()),
            },
        ],
    };
    append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    append_durable(&v.runs_path(), &staged.to_json_line()).unwrap();

    let lock = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    assert_eq!(
        v.recover(Some(&vault), 1_795_215_000, 9 * 3600, &mut notes)
            .unwrap(),
        RecoverOutcome::Done
    );
    assert_eq!(
        fs::read(&note_path).unwrap(),
        before_bytes,
        "before に戻される"
    );
    assert_eq!(
        v.read_object(&after_sha).unwrap().as_deref(),
        Some(after_bytes),
        "上書き前に取った今の中身が objects に残る"
    );
    drop(lock);
    let _ = fs::remove_dir_all(&d);

    // (c) put_object が失敗する（objects/<頭2字> の位置に通常ファイルがある）→ 対象を消さず recover が Err、staged のまま
    let d = tmp("m2-put-fail");
    let vault = d.join("vault");
    make_private_dir(&vault).unwrap();
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    let after_bytes = "消してはいけない覚え書き\n".as_bytes();
    let after_sha = sha256_hex(after_bytes);
    let note_path = vault.join("n.md");
    write_verified(&note_path, after_bytes, None).unwrap();
    make_private_dir(&v.objects_dir()).unwrap();
    write_verified(&v.objects_dir().join(&after_sha[..2]), b"not-a-dir", None).unwrap();

    let started = RunLine::Started {
        run: "r-m2c".into(),
        kind: "dream".into(),
        at: "2026-11-21T03:00:00+09:00".into(),
        of: None,
    };
    let staged = RunLine::Staged {
        run: "r-m2c".into(),
        at: "2026-11-21T03:00:01+09:00".into(),
        changes: vec![
            Change {
                target: "vault:n.md".into(),
                before: None,
                after: Some(after_sha),
            },
            Change {
                target: "summary:2026-11-04".into(),
                before: None,
                after: Some(unwritten_sha),
            },
        ],
    };
    append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    append_durable(&v.runs_path(), &staged.to_json_line()).unwrap();

    let lock = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    assert!(
        v.recover(Some(&vault), 1_795_215_000, 9 * 3600, &mut notes)
            .is_err(),
        "put_object が失敗したら recover も Err"
    );
    assert_eq!(
        fs::read(&note_path).unwrap(),
        after_bytes,
        "版に取れなければ対象を消さない"
    );
    let runs_after = read_runs(&v.runs_path()).unwrap();
    assert!(
        matches!(runs_after.last(), Some(RunLine::Staged { run, .. }) if run == "r-m2c"),
        "rolled_back を足さず staged のまま残す"
    );
    drop(lock);
    let _ = fs::remove_dir_all(&d);
}

/// L1: runs.jsonl が無いのに objects/ に中身があるときは指されない版の掃除を見送る
#[test]
fn conservative_skip_object_sweep_when_runs_missing() {
    let d = tmp("l1-no-runs");
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    let body: &[u8] = b"keep-without-runs";
    let sha = v.put_object(body).unwrap();
    assert!(!v.runs_path().exists());

    let lock = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    assert_eq!(
        v.recover(None, 1_795_215_000, 9 * 3600, &mut notes)
            .unwrap(),
        RecoverOutcome::Done
    );
    assert!(v.object_path(&sha).unwrap().exists());
    assert_eq!(v.read_object(&sha).unwrap().as_deref(), Some(body));
    assert!(
        notes
            .iter()
            .any(|n| n.contains("runs.jsonl") && n.contains("見送った")),
        "{notes:?}"
    );
    drop(lock);
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (5): Versions::check が versions 無しなら作らず通し、objects/xx/ の下の緩いファイルを見つける
#[test]
fn check_absent_and_loose_object_file() {
    let d = tmp("b8-5");
    Versions::check(&d).unwrap();
    assert!(!d.join("versions").exists(), "無ければ作らない");

    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    let sha = v.put_object(b"hello").unwrap();
    assert!(v.object_path(&sha).unwrap().exists());
    Versions::check(&d).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let obj = v.object_path(&sha).unwrap();
        fs::set_permissions(&obj, fs::Permissions::from_mode(0o644)).unwrap();
        let err = Versions::check(&d).unwrap_err();
        assert!(err.contains("権限が緩い"), "{err}");
        assert!(err.contains(&sha), "相対パスを含む: {err}");
        fs::set_permissions(&obj, fs::Permissions::from_mode(0o600)).unwrap();
        Versions::check(&d).unwrap();

        let idx = d.join("index");
        make_private_dir(&idx).unwrap();
        fs::set_permissions(&idx, fs::Permissions::from_mode(0o755)).unwrap();
        let err = Versions::check(&d).unwrap_err();
        assert!(err.contains("index") && err.contains("権限が緩い"), "{err}");
        fs::set_permissions(&idx, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let _ = fs::remove_dir_all(&d);
}

/// 並列 write_verified で一時ファイル名がぶつからない
#[test]
fn concurrent_write_verified_does_not_collide() {
    let d = tmp("b8-5b-conc");
    // 別々の対象を同じフォルダ内で同時に書く: すべて成功する
    let pa = d.join("a.json");
    let pb = d.join("b.json");
    let (pa1, pb1) = (pa.clone(), pb.clone());
    let h1 = std::thread::spawn(move || {
        for i in 0..30 {
            write_verified(&pa1, format!("a-{i}").as_bytes(), None).unwrap();
        }
    });
    let h2 = std::thread::spawn(move || {
        for i in 0..30 {
            write_verified(&pb1, format!("b-{i}").as_bytes(), None).unwrap();
        }
    });
    h1.join().unwrap();
    h2.join().unwrap();
    assert_eq!(fs::read_to_string(&pa).unwrap(), "a-29");
    assert_eq!(fs::read_to_string(&pb).unwrap(), "b-29");

    // 同じ対象への同時書き込みでも一時ファイル名がぶつからない（読み戻し競合以外の誤りが出ない）
    let p = d.join("shared.json");
    let p1 = p.clone();
    let p2 = p.clone();
    let h1 = std::thread::spawn(move || {
        for i in 0..30 {
            if let Err(e) = write_verified(&p1, format!("thread-1-{i}").as_bytes(), None) {
                match e {
                    WriteError::Io(msg) if msg == "読み戻しが一致しない" => {}
                    other => panic!("unexpected error: {other:?}"),
                }
            }
        }
    });
    let h2 = std::thread::spawn(move || {
        for i in 0..30 {
            if let Err(e) = write_verified(&p2, format!("thread-2-{i}").as_bytes(), None) {
                match e {
                    WriteError::Io(msg) if msg == "読み戻しが一致しない" => {}
                    other => panic!("unexpected error: {other:?}"),
                }
            }
        }
    });
    h1.join().unwrap();
    h2.join().unwrap();
    let got = fs::read_to_string(&p).unwrap();
    assert!(
        got.starts_with("thread-1-") || got.starts_with("thread-2-"),
        "{got}"
    );
    let leftover: Vec<_> = fs::read_dir(&d)
        .unwrap()
        .flatten()
        .filter(|e| is_dc_temp_name(&e.file_name().to_string_lossy()))
        .collect();
    assert!(leftover.is_empty());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn week_month_target_aliases_match_summary_prefix() {
    let d = tmp("week-month-targets");
    let ver = Versions::new(&d);
    assert!(ver.target_path("summary:2026-11-04", None).is_ok());
    assert!(ver.target_path("pins", None).is_ok());
    assert!(ver
        .target_path("vault:..//x", Some(&d))
        .unwrap_err()
        .contains("不正"));
    assert!(ver
        .target_path("vault:/abs", Some(&d))
        .unwrap_err()
        .contains("不正"));
    assert!(ver
        .target_path("archive:../r", None)
        .unwrap_err()
        .contains("不正"));
    assert!(ver.target_path("summary:not-a-date", None).is_err());
    let week = ver.target_path("week:2026-W44", None).unwrap();
    let week_via_summary = ver.target_path("summary:2026-W44", None).unwrap();
    assert_eq!(week, week_via_summary);
    assert!(
        week.ends_with("summary/week/2026-W44.json")
            || week.ends_with("summary\\week\\2026-W44.json")
    );
    let month = ver.target_path("month:2026-10", None).unwrap();
    let month_via_summary = ver.target_path("summary:2026-10", None).unwrap();
    assert_eq!(month, month_via_summary);
    assert!(ver.target_path("week:not-a-week", None).is_err());
    assert!(ver.target_path("month:not-a-month", None).is_err());
    let _ = fs::remove_dir_all(&d);
}
