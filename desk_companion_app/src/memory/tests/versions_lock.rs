//! 記憶の試験: 版の層: 起動時の後始末・ロックと回復の決まり（PR1a）

use super::*;

// ---------- PR1a: 版の層・起動時の後始末・ロックと回復の決まり ----------

#[test]
fn versions_off_creates_no_versions_dir() {
    let d = tmp("ver-off");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋に行ったよ", "いいね")
        .unwrap();
    let mut notes = Vec::new();
    let mut m = Memory::open(
        &d,
        Some(fake(true)),
        0,
        Some("2026-11-05".into()),
        false,
        &mut notes,
    )
    .unwrap();
    assert!(
        !d.join("versions").exists(),
        "オフなら versions/ を作らない"
    );
    wait_job(&mut m, &mut notes);
    assert!(!d.join("versions").exists());
    assert!(d.join("summary/2026-11-04.json").exists());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn versions_keep_mode_uses_write_verified_for_summaries() {
    let d = tmp("ver-store");
    let mut notes = Vec::new();
    let m = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    let sum = Summary {
        date: "2026-11-04".into(),
        text: "日次の本文。".into(),
        turns: 1,
        ext: None,
    };
    versions::Versions::fail_after(1);
    assert!(m.store().save_summary(&sum).is_err());
    assert!(!d.join("summary/2026-11-04.json").exists());

    versions::Versions::fail_after(1);
    assert!(m.store().save_week("2026-W45", "週の本文。", 1).is_err());
    assert!(!d.join("summary/week/2026-W45.json").exists());

    versions::Versions::fail_after(0);
    m.store().save_summary(&sum).unwrap();
    m.store().save_week("2026-W45", "週の本文。", 1).unwrap();
    assert!(d.join("summary/2026-11-04.json").exists());
    assert!(d.join("summary/week/2026-W45.json").exists());
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (3b): 戻す途中の回がある置き場を開くと、手順 8 が beat のあと・expire/cleanup/reload より前に終わる
#[test]
fn versions_b8_3b_recovery_before_expire_cleanup_reload() {
    let d = tmp("ver-3b");
    let s = Store::open_in(&d, true).unwrap();
    let v = versions::Versions::new(&d);
    v.ensure_dir().unwrap();

    let old_summary = serde_json::json!({
        "date": "2026-11-04",
        "text": "元の要約。",
        "chars": 5,
        "turns": 1,
        "ext": null,
        "made_at": 100
    })
    .to_string();
    let bad_summary = serde_json::json!({
        "date": "2026-11-04",
        "text": "途中の要約。",
        "chars": 6,
        "turns": 1,
        "ext": null,
        "made_at": 101
    })
    .to_string();
    let before_sha = v.put_object(old_summary.as_bytes()).unwrap();
    let after_sha = v.put_object(bad_summary.as_bytes()).unwrap();
    let unwritten_sha = v.put_object(b"unwritten").unwrap();
    // 対象 1 つだけ after が書かれ、2 つ目はまだ書かれていない staged の回
    versions::write_verified(
        &d.join("summary/2026-11-04.json"),
        bad_summary.as_bytes(),
        None,
    )
    .unwrap();
    let started = versions::RunLine::Started {
        run: "r-3b".into(),
        kind: "tidy".into(),
        at: "2026-11-05T00:00:00+00:00".into(),
        of: None,
    };
    let staged = versions::RunLine::Staged {
        run: "r-3b".into(),
        at: "2026-11-05T00:00:01+00:00".into(),
        changes: vec![
            versions::Change {
                target: "summary:2026-11-04".into(),
                before: Some(before_sha),
                after: Some(after_sha),
            },
            versions::Change {
                target: "summary:2026-11-03".into(),
                before: None,
                after: Some(unwritten_sha),
            },
        ],
    };
    versions::append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    versions::append_durable(&v.runs_path(), &staged.to_json_line()).unwrap();
    drop(s);

    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    assert!(d.join("running").exists(), "beat が先に書かれている");
    assert_eq!(m.trace, vec!["recovery", "expire", "cleanup", "reload"]);
    // reload が回復後の元の要約を読んでいる
    let (block, _) = m.block_for("やあ").unwrap();
    assert!(block.contains("元の要約。"), "{block}");
    assert!(!block.contains("途中の要約。"), "{block}");
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::RolledBack { run, .. }) if run == "r-3b"
    ));
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (3c): vault:* を持つ staged の回を保管庫なしで開くと staged のまま残り、expire/cleanup しない。
/// 保管庫を渡して開くと手順 8 で片付く
#[test]
fn versions_b8_3c_vault_target_without_and_with_vault_root() {
    let d = tmp("ver-3c");
    let vault = d.join("vault");
    let _ = Store::open_in(&d, true).unwrap();
    let v = versions::Versions::new(&d);
    v.ensure_dir().unwrap();

    let before = "元のあなたのこと\n".as_bytes();
    let after = "書き換え後のあなたのこと\n".as_bytes();
    let before_sha = v.put_object(before).unwrap();
    let after_sha = v.put_object(after).unwrap();
    let unwritten_sha = v.put_object(b"second-target").unwrap();
    versions::write_verified(&vault.join("あなたのこと.md"), after, None).unwrap();

    let started = versions::RunLine::Started {
        run: "r-3c".into(),
        kind: "dream".into(),
        at: "2026-11-05T00:00:00+00:00".into(),
        of: None,
    };
    let staged = versions::RunLine::Staged {
        run: "r-3c".into(),
        at: "2026-11-05T00:00:01+00:00".into(),
        changes: vec![
            versions::Change {
                target: "vault:あなたのこと.md".into(),
                before: Some(before_sha),
                after: Some(after_sha),
            },
            versions::Change {
                target: "summary:2026-11-04".into(),
                before: None,
                after: Some(unwritten_sha),
            },
        ],
    };
    versions::append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    versions::append_durable(&v.runs_path(), &staged.to_json_line()).unwrap();

    // 保管庫の場所なしで開く
    let mut notes = Vec::new();
    let mut m1 = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    assert!(!m1.trace.contains(&"expire"), "{:?}", m1.trace);
    assert!(!m1.trace.contains(&"cleanup"), "{:?}", m1.trace);
    assert!(m1.recovery_impossible);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::Staged { run, .. }) if run == "r-3c"
    ));
    assert!(notes.iter().any(|n| n.contains("保管庫")), "{notes:?}");
    // 次の beat でも取り直さない
    let t1 = m1.last_beat + BEAT_S;
    m1.trace.clear();
    m1.tick_at(t1, true, false, &mut notes);
    assert!(m1.trace.is_empty(), "{:?}", m1.trace);
    m1.finish(&mut notes);

    // 保管庫の場所を渡して開く → 手順 8 で片付く
    let mut notes = Vec::new();
    let mut m2 = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        true,
        None,
        Some(vault.clone()),
        &mut notes,
    )
    .unwrap();
    assert_eq!(m2.trace, vec!["recovery", "expire", "cleanup", "reload"]);
    assert_eq!(fs::read(vault.join("あなたのこと.md")).unwrap(), before);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::RolledBack { run, .. }) if run == "r-3c"
    ));
    m2.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (3d): 回復の決まりの入り口（ロック保持中の起動・日替わり → ロック解放後の beat で
/// recovery → expire → cleanup → reload → load_head、job_due 立て直し、入り口の (3)）
#[test]
fn versions_b8_3d_lock_pass_entry_day_change_and_retry() {
    let d = tmp("ver-3d");
    let _ = Store::open_in(&d, true).unwrap();
    let v = versions::Versions::new(&d);
    v.ensure_dir().unwrap();

    let old_body = r#"{"date":"2026-11-04","text":"前。"}"#.as_bytes();
    let new_body = r#"{"date":"2026-11-04","text":"後。"}"#.as_bytes();
    let before_sha = v.put_object(old_body).unwrap();
    let after_sha = v.put_object(new_body).unwrap();
    let missing_sha = v.put_object(b"unwritten").unwrap();
    versions::write_verified(&d.join("summary/2026-11-04.json"), new_body, None).unwrap();
    let started = versions::RunLine::Started {
        run: "r-3d".into(),
        kind: "tidy".into(),
        at: "2026-11-05T00:00:00+00:00".into(),
        of: None,
    };
    let staged = versions::RunLine::Staged {
        run: "r-3d".into(),
        at: "2026-11-05T00:00:01+00:00".into(),
        changes: vec![
            versions::Change {
                target: "summary:2026-11-04".into(),
                before: Some(before_sha),
                after: Some(after_sha),
            },
            versions::Change {
                target: "summary:2026-11-03".into(),
                before: None,
                after: Some(missing_sha),
            },
        ],
    };
    versions::append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    versions::append_durable(&v.runs_path(), &staged.to_json_line()).unwrap();

    // 試験がロックを持ったまま開く
    let holder = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    let mut m =
        Memory::open_with_versions(&d, None, 0, None, true, None, None, &mut notes).unwrap();
    assert!(!m.trace.contains(&"recovery"), "{:?}", m.trace);
    assert!(!m.trace.contains(&"expire"), "{:?}", m.trace);
    assert!(!m.trace.contains(&"cleanup"), "{:?}", m.trace);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::Staged { run, .. }) if run == "r-3d"
    ));

    // ロックを持ったまま試験の時計で日替わりを起こす（正午基準で壁時計に依らず決定的にする）
    m.trace.clear();
    let base = day_number("2026-11-05").unwrap() * 86_400 + 12 * 3600;
    m.today = "2026-11-05".into();
    m.last_beat = base;
    let t_next_day = base + 86_400;
    m.tick_at(t_next_day, false, false, &mut notes);
    assert_eq!(m.today(), "2026-11-06", "self.today は進む");
    assert!(
        m.trace.is_empty(),
        "日替わりのディスク仕事は呼ばれない: {:?}",
        m.trace
    );
    m.record_turn("新しい日の挨拶", "おはよう", &mut notes);
    assert!(
        d.join("stm/2026-11-06.jsonl").exists(),
        "新しい日の stm/ に入る"
    );

    // ロックを手放したあとの、頼みの走っていない beat で順に回復・保留の仕事を行う
    drop(holder);
    m.job_due = false;
    m.tick_at(t_next_day + BEAT_S, false, false, &mut notes);
    assert_eq!(
        m.trace,
        vec!["recovery", "expire", "cleanup", "reload", "load_head"]
    );
    assert!(m.job_due, "job_due が立て直される");
    assert_eq!(
        fs::read(d.join("summary/2026-11-04.json")).unwrap(),
        old_body
    );
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::RolledBack { run, .. }) if run == "r-3d"
    ));

    // 入り口の (3) を trace で確かめる（summarizer なしなので整理は走らない）
    m.trace.clear();
    m.tick_at(t_next_day + BEAT_S, true, false, &mut notes);
    assert_eq!(m.trace, vec!["start"]);

    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (5b): ロック保持中の 2 つ目の Memory::open は版の層を書かず .lock のバイトも変えない。
/// 手放すと取れ、残った一時ファイル（versions/ と summary/）は次の回復で消える
#[test]
fn versions_b8_5b_lock_contention_and_temp_sweep() {
    let d = tmp("ver-5b");
    let _ = Store::open_in(&d, true).unwrap();
    let v = versions::Versions::new(&d);
    v.ensure_dir().unwrap();

    let started = versions::RunLine::Started {
        run: "r-5b".into(),
        kind: "tidy".into(),
        at: "2026-11-05T00:00:00+00:00".into(),
        of: None,
    };
    versions::append_durable(&v.runs_path(), &started.to_json_line()).unwrap();

    // 残った一時ファイルを versions/ と summary/ の下に置く
    let tmp_v = v.root().join(".pins.json.dc-777-0.tmp");
    let tmp_s = d.join("summary/.2026-11-04.json.dc-777-1.tmp");
    versions::write_verified(&tmp_v, b"stale-v", None).unwrap();
    versions::write_verified(&tmp_s, b"stale-s", None).unwrap();

    // 1 つ目の持ち主が .lock に目印のバイトを書いて排他ロックを持つ
    let mut lock_opts = fs::OpenOptions::new();
    lock_opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_opts.mode(0o600);
    }
    let mut holder_file = lock_opts.open(v.lock_path()).unwrap();
    holder_file.write_all(b"holder-lock-bytes").unwrap();
    holder_file.sync_all().unwrap();
    holder_file.try_lock().unwrap();

    let lock_bytes_before = fs::read(v.lock_path()).unwrap();
    let runs_bytes_before = fs::read(v.runs_path()).unwrap();
    let list_versions = |root: &Path| -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let listing_before = list_versions(&v.root());

    // 2 つ目の Memory::open_with_versions は版の層を何も書かない
    let mut notes = Vec::new();
    let mut m2 = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    assert_eq!(fs::read(v.lock_path()).unwrap(), lock_bytes_before);
    assert_eq!(fs::read(v.runs_path()).unwrap(), runs_bytes_before);
    assert_eq!(list_versions(&v.root()), listing_before);
    assert!(tmp_v.exists() && tmp_s.exists(), "ロック無しでは消さない");
    assert!(
        notes.iter().any(|n| n.contains("版を書いている")),
        "{notes:?}"
    );
    m2.finish(&mut notes);

    // 持ち主がロックを手放すと、次の open がロックを取って回復し一時ファイルも消す
    let _ = holder_file.unlock();
    drop(holder_file);
    let mut notes = Vec::new();
    let mut m3 = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::Aborted { run, .. }) if run == "r-5b"
    ));
    assert!(
        !tmp_v.exists() && !tmp_s.exists(),
        "残った一時ファイルは消える"
    );
    assert!(v.lock_path().exists(), "解放後も .lock は残る");
    m3.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn versions_guard_checked_before_lock_pass() {
    // 見張りが控えている間は、版の層の入り口（lock_pass）に入らない（ロックを取らない）
    let d = tmp("ver-guard");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋に行ったよ", "いいね")
        .unwrap();
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        Some(fake(true)),
        0,
        Some("2026-11-05".into()),
        false,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    let span = crate::ext::QuietSpan::parse("01:00-06:00").unwrap();
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(unix_hm(
        "2026-11-05",
        2,
        0,
        0,
    )));
    let tight = Arc::new(AtomicBool::new(false));
    let g = guard_with(vec![span], None, None, None, 0, clock.clone(), tight);
    m.set_guard(g, &mut notes);

    // 別のハンドルで .lock の排他ロックを先に持った状態にする
    let v = versions::Versions::new(&d);
    let holder = v.try_lock().unwrap().unwrap();
    assert!(!m.lock_failed_logged);

    m.trace.clear();
    let before_guard_notes = notes.len();
    m.tick(true, &mut notes);
    assert!(m.job.is_none(), "窓の中では始めない");
    assert!(
        !m.trace.contains(&"start"),
        "見張りが控えたら入り口に入らない: {:?}",
        m.trace
    );
    assert!(
        !m.lock_failed_logged,
        "見張りが控えている間はロックを取りに行かない"
    );
    assert!(
        notes[before_guard_notes..]
            .iter()
            .all(|n| !n.contains("版を書いている") && !n.contains("ロックを取れない")),
        "見張りが控えている間はロック失敗の記録が出ない: {:?}",
        &notes[before_guard_notes..]
    );

    // 窓の外へ時計を進めるとロックを取りに行き、競合でロック失敗の記録が出る
    clock.store(unix_hm("2026-11-05", 12, 0, 0), Ordering::SeqCst);
    let before_lock_notes = notes.len();
    m.tick(true, &mut notes);
    assert!(
        m.lock_failed_logged,
        "窓の外に出たらロックを取りに行って競合を検知する"
    );
    assert!(
        notes[before_lock_notes..]
            .iter()
            .any(|n| n.contains("版を書いている")),
        "ロック失敗の記録が出る: {:?}",
        &notes[before_lock_notes..]
    );
    assert!(m.job.is_none(), "ロックが取れなければ始めない");
    assert!(!m.trace.contains(&"start"), "{:?}", m.trace);

    // ロックを手放すと入り口を通って始まる（L3: 失敗のあと ChooseJob の取り直しは BEAT_S 後）
    drop(holder);
    m.tick_at(unix_now() + BEAT_S, true, false, &mut notes);
    assert!(!m.lock_failed_logged);
    assert!(m.trace.contains(&"start"), "{:?}", m.trace);
    assert!(m.job.is_some());
    wait_job(&mut m, &mut notes);
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// L3: ChooseJob のロック取り直しは、失敗から BEAT_S（10 秒）たつまで行わない
#[test]
fn versions_l3_choosejob_lock_retry_every_beat() {
    let d = tmp("ver-l3");
    let _ = Store::open_in(&d, true).unwrap();
    let v = versions::Versions::new(&d);
    v.ensure_dir().unwrap();
    let holder = v.try_lock().unwrap().unwrap();
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    // 起動時の lock_pass は失敗済み。beat を動かさず ChooseJob だけを見る
    let now = m.last_beat;
    m.job_due = true;
    m.resume_at = 0;
    m.tick_at(now, true, false, &mut notes);
    assert_eq!(m.lock_retry_at, now + BEAT_S);
    m.tick_at(now + BEAT_S - 1, true, false, &mut notes);
    assert_eq!(
        m.lock_retry_at,
        now + BEAT_S,
        "10 秒未満では ChooseJob の取り直しをしない"
    );
    m.tick_at(now + BEAT_S, true, false, &mut notes);
    assert_eq!(m.lock_retry_at, now + BEAT_S + BEAT_S);
    drop(holder);
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// L5: 保管庫なしで MissingVault になったあと、set_dream で場所が付いたら回復をやり直す
#[test]
fn versions_l5_set_dream_clears_missing_vault() {
    let d = tmp("ver-l5");
    let vault_dir = d.join("vault");
    let _ = Store::open_in(&d, true).unwrap();
    let v = versions::Versions::new(&d);
    v.ensure_dir().unwrap();

    let before = "元のあなたのこと\n".as_bytes();
    let after = "書き換え後のあなたのこと\n".as_bytes();
    let before_sha = v.put_object(before).unwrap();
    let after_sha = v.put_object(after).unwrap();
    let unwritten_sha = v.put_object(b"second-target").unwrap();
    versions::write_verified(&vault_dir.join("あなたのこと.md"), after, None).unwrap();
    let started = versions::RunLine::Started {
        run: "r-l5".into(),
        kind: "dream".into(),
        at: "2026-11-05T00:00:00+00:00".into(),
        of: None,
    };
    let staged = versions::RunLine::Staged {
        run: "r-l5".into(),
        at: "2026-11-05T00:00:01+00:00".into(),
        changes: vec![
            versions::Change {
                target: "vault:あなたのこと.md".into(),
                before: Some(before_sha),
                after: Some(after_sha),
            },
            versions::Change {
                target: "summary:2026-11-04".into(),
                before: None,
                after: Some(unwritten_sha),
            },
        ],
    };
    versions::append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    versions::append_durable(&v.runs_path(), &staged.to_json_line()).unwrap();

    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    assert!(m.recovery_impossible);
    assert!(m.lock_failed_logged);
    assert!(!m.recovered);

    let vault = dream::Vault::open(&vault_dir).unwrap();
    let ask: dream::Asker = std::sync::Arc::new(|_p, _i, _n, _s| Ok(String::new()));
    m.set_dream(ask, vault, &mut notes);
    assert!(!m.recovery_impossible);
    assert!(!m.lock_failed_logged);
    assert!(!m.recovered, "recovered は下ろしたまま、recover に任せる");

    m.trace.clear();
    let t = m.last_beat + BEAT_S;
    m.tick_at(t, false, false, &mut notes);
    assert_eq!(
        m.trace,
        vec!["recovery", "expire", "cleanup", "reload", "load_head"]
    );
    assert!(m.recovered);
    assert_eq!(fs::read(vault_dir.join("あなたのこと.md")).unwrap(), before);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::RolledBack { run, .. }) if run == "r-l5"
    ));
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}
