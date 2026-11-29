//! 記憶の試験: 版の層: 整理の一括の置き換え（手順 1〜7 の接続・ロック保持・cleanup・tidy。PR1b）

use super::*;

// ---------- PR1b: 整理の一括置き換え（手順 1〜7 の接続・ロック保持・cleanup・tidy） ----------

/// B-8 (3e):
/// (1) 整理の回がロックを保持中の日替わり → 終了まで expire/cleanup/reload は走らず、次の start_job の (2) で先に走る
/// (2) rollup 週の回はロックを 1 度だけ取る（finish_period が 2 度目を取らない）
/// (3) 試験が .lock を保持中は start_job / start_tidy が runs.jsonl に started を足さない
#[test]
fn pr1b_b8_3e_day_change_during_run_rollup_single_lock_and_blocked_start() {
    // (1) ロック保持中の日替わり → 次の start_job の (2) で頼み選択より前に実行される
    let d = tmp("pr1b-3e-day");
    let (gate_tx, gate_rx) = channel::<()>();
    let gate_rx = Arc::new(std::sync::Mutex::new(Some(gate_rx)));
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_c = calls.clone();
    let sum: Summarizer = Arc::new(move |_p: &str, _i: &str, _s: &AtomicBool| {
        let idx = calls_c.fetch_add(1, Ordering::SeqCst);
        if idx == 0 {
            if let Some(rx) = gate_rx.lock().unwrap().take() {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
            Ok("四日の要約。".into())
        } else {
            Ok("五日の要約。".into())
        }
    });
    let mut notes = Vec::new();
    let mut m =
        Memory::open_with_versions(&d, Some(sum), 0, None, false, None, None, &mut notes).unwrap();
    let v = versions::Versions::new(&d);
    let base = day_number("2026-11-05").unwrap() * 86_400 + 12 * 3600;
    m.today = "2026-11-05".into();
    m.last_beat = base;
    m.store
        .append_turn("2026-11-04", "四日の会話", "うん")
        .unwrap();
    m.store
        .append_turn("2026-11-05", "五日の会話", "うん")
        .unwrap();
    m.job_due = true;
    m.resume_at = 0;
    m.trace.clear();

    // 1 回目の頼みを開始 → ロックを保持したまま走る
    m.tick_at(base, true, false, &mut notes);
    assert!(m.job.is_some());
    assert!(m.held_lock.is_some(), "整理のあいだロックを保持する");
    assert!(
        v.try_lock().unwrap().is_none(),
        "別の取り手はロックを取れない"
    );

    // 実行中に日替わりを起こす → self.today は進むが、expire/cleanup/reload はまだ走らない
    let t_next = base + 86_400;
    m.trace.clear();
    m.tick_at(t_next, true, false, &mut notes);
    assert_eq!(m.today(), "2026-11-06");
    assert_eq!(m.pending_work, Some(PendingWork::DayChange));
    assert!(
        !m.trace.contains(&"expire")
            && !m.trace.contains(&"cleanup")
            && !m.trace.contains(&"reload"),
        "ロック保持中は日替わりのディスク仕事を行わない: {:?}",
        m.trace
    );
    assert!(m.held_lock.is_some());

    // 1 回目の頼みを終える（同じ時刻 t_next なので beat を待たない）
    let _ = gate_tx.send(());
    wait_current_job_at(&mut m, t_next, &mut notes);
    assert!(m.held_lock.is_none(), "終了時にロックを手放す");
    assert!(m.job_due, "次の日の分が残っている");
    assert_eq!(m.pending_work, Some(PendingWork::DayChange));

    // beat を待たずに次の tick で ChooseJob に入り、(2) の保留仕事が (3) start より前に実行される
    m.trace.clear();
    m.tick_at(t_next, true, false, &mut notes);
    assert_eq!(
        m.trace,
        vec!["expire", "cleanup", "reload", "load_head", "start"]
    );
    assert!(m.job.is_some());
    wait_current_job_at(&mut m, t_next, &mut notes);
    assert!(d.join("summary/2026-11-04.json").exists());
    assert!(d.join("summary/2026-11-05.json").exists());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);

    // (2) rollup 週の回はロックを 1 度だけ取る
    let d = tmp("pr1b-3e-rollup");
    let s = Store::open_in(&d, true).unwrap();
    for (day, text) in [("2026-11-04", "四日。"), ("2026-11-05", "五日。")] {
        s.save_summary(&Summary {
            date: day.into(),
            text: text.into(),
            turns: 1,
            ext: None,
        })
        .unwrap();
    }
    let roll_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        Some(counting("週のまとめ。", roll_calls)),
        0,
        Some("2026-11-09".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    let t0 = m.last_beat;
    m.lock_acquires = 0;
    m.trace.clear();
    m.tick_at(t0, true, false, &mut notes);
    assert!(m.job.is_some());
    assert!(m.held_lock.is_some());
    assert_eq!(m.lock_acquires, 1);
    wait_current_job_at(&mut m, t0, &mut notes);
    assert!(m.held_lock.is_none());
    assert_eq!(
        m.lock_acquires, 1,
        "rollup 週の回全体でロック取得は 1 度だけ"
    );
    assert_eq!(m.trace.iter().filter(|&&x| x == "start").count(), 1);
    assert!(d.join("summary/week/2026-W45.json").exists());
    assert!(!d.join("summary/2026-11-04.json").exists());
    assert!(!d.join("summary/2026-11-05.json").exists());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);

    // (3) 試験が .lock を保持中は start_job / start_tidy が runs.jsonl に started を足さない
    let d = tmp("pr1b-3e-held");
    let vault_dir = d.join("vault");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "紅茶の話", "うん").unwrap();
    let vault = dream::Vault::open(&vault_dir).unwrap();
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        Some(fake(true)),
        0,
        Some("2026-11-05".into()),
        false,
        None,
        Some(vault_dir.clone()),
        &mut notes,
    )
    .unwrap();
    m.set_dream(simple_dream_asker("紅茶が好き"), vault, &mut notes);
    let v = versions::Versions::new(&d);
    let holder = v.try_lock().unwrap().unwrap();
    let t0 = m.last_beat;
    m.job_due = true;
    m.resume_at = 0;
    m.lock_retry_at = 0;
    m.tick_at(t0, true, false, &mut notes);
    assert!(m.job.is_none());
    assert!(versions::read_runs(&v.runs_path()).unwrap().is_empty());

    // start_tidy 側もロック保持中は started を足さない
    m.job_due = false;
    m.tidy_at = 0;
    m.last_busy = 0;
    m.lock_retry_at = 0;
    m.tick_at(t0 + TIDY_IDLE_S + 10, true, false, &mut notes);
    assert!(m.job.is_none());
    assert!(versions::read_runs(&v.runs_path()).unwrap().is_empty());
    drop(holder);
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (6): Memory 通しで dream の頭の中の頼みを STREAM_STOPPED で止めると、
/// 版オンでは日記・覚え書き・要約が一切書かれず aborted、版オフでは従来どおり書かれている
#[test]
fn pr1b_b8_6_dream_head_stopped_end_to_end_versions_on_vs_off() {
    let head_stop_asker: dream::Asker = Arc::new(|p: &str, _i: &str, _n, _s: &AtomicBool| {
        if p.ends_with(dream::DIARY_PROMPT) {
            Ok("日記: 金曜に面接があるって聞いた。\n要約: 面接の話。".into())
        } else if p.ends_with(dream::FACTS_PROMPT) {
            Ok("分かったこと: 猫を飼っている".into())
        } else if p.ends_with(dream::THREADS_PROMPT) {
            Ok("続き: 金曜の面接".into())
        } else if p == dream::HEAD_PROMPT {
            Err(crate::llm_stream::STREAM_STOPPED.into())
        } else {
            Ok("いいえ".into())
        }
    });

    // 版オン: ディスクに何も書かれず aborted
    let d_on = tmp("pr1b-6-on");
    let vault_on_dir = d_on.join("vault");
    Store::open(&d_on)
        .unwrap()
        .append_turn("2026-11-04", "金曜に面接なんだ", "がんばってね")
        .unwrap();
    let vault_on = dream::Vault::open(&vault_on_dir).unwrap();
    let mut notes = Vec::new();
    let mut m_on = Memory::open_with_versions(
        &d_on,
        None,
        0,
        Some("2026-11-05".into()),
        false,
        None,
        Some(vault_on_dir.clone()),
        &mut notes,
    )
    .unwrap();
    m_on.set_dream(head_stop_asker.clone(), vault_on, &mut notes);
    let t0 = m_on.last_beat;
    m_on.tick_at(t0, true, false, &mut notes);
    wait_current_job_at(&mut m_on, t0, &mut notes);
    assert!(!vault_on_dir.join("日記/2026-11-04.md").exists());
    assert!(!vault_on_dir.join(dream::FACTS_FILE).exists());
    assert!(!vault_on_dir.join(dream::THREADS_FILE).exists());
    assert!(!vault_on_dir.join(dream::HEAD_FILE).exists());
    assert!(!d_on.join("summary/2026-11-04.json").exists());
    assert!(d_on.join("stm/2026-11-04.jsonl").exists());
    assert!(m_on.held_lock.is_none());
    assert!(m_on.job_due && m_on.attempts.is_empty());
    let v = versions::Versions::new(&d_on);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(matches!(
        &lines[0],
        versions::RunLine::Started { kind, .. } if kind == "dream"
    ));
    assert!(matches!(&lines[1], versions::RunLine::Aborted { .. }));
    m_on.finish(&mut notes);
    let _ = fs::remove_dir_all(&d_on);

    // 版オフ: 従来のふるまい（日記・覚え書きは書かれ、versions/ は作られない）
    let d_off = tmp("pr1b-6-off");
    let vault_off_dir = d_off.join("vault");
    Store::open(&d_off)
        .unwrap()
        .append_turn("2026-11-04", "金曜に面接なんだ", "がんばってね")
        .unwrap();
    let vault_off = dream::Vault::open(&vault_off_dir).unwrap();
    let mut notes = Vec::new();
    let mut m_off = Memory::open(
        &d_off,
        None,
        0,
        Some("2026-11-05".into()),
        false,
        &mut notes,
    )
    .unwrap();
    m_off.set_dream(head_stop_asker, vault_off, &mut notes);
    let t0 = m_off.last_beat;
    m_off.tick_at(t0, true, false, &mut notes);
    wait_current_job_at(&mut m_off, t0, &mut notes);
    assert!(vault_off_dir.join("日記/2026-11-04.md").exists());
    assert!(vault_off_dir.join(dream::FACTS_FILE).exists());
    assert!(vault_off_dir.join(dream::THREADS_FILE).exists());
    assert!(!vault_off_dir.join(dream::HEAD_FILE).exists());
    assert!(!d_off.join("versions").exists());
    m_off.finish(&mut notes);
    let _ = fs::remove_dir_all(&d_off);
}

/// B-8 (7): Memory 通しで整理の途中にファイルが書き換わると aborted になり、
/// 失敗に数えず job_due が立って次の機会で作り直される
#[test]
fn pr1b_b8_7_file_changed_during_run_aborts_and_rebuilds() {
    let d = tmp("pr1b-7");
    let vault_dir = d.join("vault");
    Store::open(&d)
        .unwrap()
        .append_turn("2026-11-04", "紅茶が好きなんだ", "いいね")
        .unwrap();
    let vault = dream::Vault::open(&vault_dir).unwrap();
    vault
        .write(
            dream::FACTS_FILE,
            "# あなたのこと\n\n- 猫のミケがいる（[[2026-11-01]]）\n",
        )
        .unwrap();
    let edited_once = Arc::new(AtomicBool::new(false));
    let facts_path = vault_dir.join(dream::FACTS_FILE);
    let owner_body = "# あなたのこと\n\n- オーナーが整理中に足した行\n";
    let ask: dream::Asker = Arc::new(move |p: &str, _i: &str, _n, _s: &AtomicBool| {
        if p == dream::HEAD_PROMPT && !edited_once.swap(true, Ordering::SeqCst) {
            versions::write_verified(&facts_path, owner_body.as_bytes(), None).unwrap();
        }
        Ok(if p.ends_with(dream::DIARY_PROMPT) {
            "日記: 紅茶の話をした。\n要約: 紅茶の話。".into()
        } else if p.ends_with(dream::FACTS_PROMPT) {
            "分かったこと: 紅茶が好き".into()
        } else if p.ends_with(dream::THREADS_PROMPT) {
            String::new()
        } else if p == dream::CLOSE_PROMPT {
            "いいえ".into()
        } else {
            "相手は紅茶が好きみたい。".into()
        })
    });
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        false,
        None,
        Some(vault_dir.clone()),
        &mut notes,
    )
    .unwrap();
    m.set_dream(ask, vault, &mut notes);
    let t0 = m.last_beat;
    m.tick_at(t0, true, false, &mut notes);
    wait_current_job_at(&mut m, t0, &mut notes);

    let v = versions::Versions::new(&d);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::Aborted { .. })
    ));
    assert_eq!(
        fs::read_to_string(vault_dir.join(dream::FACTS_FILE)).unwrap(),
        owner_body,
        "オーナーの編集がそのまま残る"
    );
    assert!(!d.join("summary/2026-11-04.json").exists());
    assert!(d.join("stm/2026-11-04.jsonl").exists());
    assert!(m.job_due, "次の機会に作り直す");
    assert!(m.attempts.is_empty() && m.failed_days.is_empty());
    assert!(m.held_lock.is_none());

    // 次の機会で作り直して applied になる
    wait_job_at(&mut m, t0, &mut notes);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::Applied { .. })
    ));
    let facts_after = fs::read_to_string(vault_dir.join(dream::FACTS_FILE)).unwrap();
    assert!(facts_after.contains("オーナーが整理中に足した行"));
    assert!(facts_after.contains("紅茶が好き"));
    assert!(!d.join("stm/2026-11-04.jsonl").exists());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (8): Memory 通しで 61 件目の fact が archive/<run>.jsonl に入り applied。
/// 手順 6 で fail_after(n) を起こすと facts と archive の両方が戻り rolled_back、失敗に数えられる
#[test]
fn pr1b_b8_8_facts_overflow_archive_and_step6_rollback() {
    let _reset = FailReset;
    let make_60_facts = || -> String {
        let mut ls = vec!["# あなたのこと".to_string(), String::new()];
        ls.push("- 最初の覚え書き（[[2026-10-01]]）".to_string());
        for i in 1..dream::FACTS_MAX {
            ls.push(format!("- 覚え書き番号{i}（[[2026-10-15]]）"));
        }
        format!("{}\n", ls.join("\n"))
    };

    // 成功パス: archive/<run>.jsonl ができ、run は applied
    let d = tmp("pr1b-8-ok");
    let vault_dir = d.join("vault");
    Store::open(&d)
        .unwrap()
        .append_turn("2026-11-04", "紅茶が大好き", "いいね")
        .unwrap();
    let vault = dream::Vault::open(&vault_dir).unwrap();
    vault.write(dream::FACTS_FILE, &make_60_facts()).unwrap();
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        false,
        None,
        Some(vault_dir.clone()),
        &mut notes,
    )
    .unwrap();
    m.set_dream(simple_dream_asker("紅茶が大好き"), vault, &mut notes);
    let t0 = m.last_beat;
    wait_job_at(&mut m, t0, &mut notes);

    let v = versions::Versions::new(&d);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    let run_id = lines
        .iter()
        .find_map(|l| l.run_id().map(String::from))
        .unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::Applied { run, counts, .. })
            if run == &run_id && counts.get("archived") == Some(&1)
    ));
    let arch_path = v.archive_dir().join(format!("{run_id}.jsonl"));
    assert!(arch_path.exists(), "archive/<run>.jsonl が作られる");
    let arch_text = fs::read_to_string(&arch_path).unwrap();
    let arch_items: Vec<versions::ArchiveItem> = arch_text
        .lines()
        .map(|l| versions::ArchiveItem::from_json_line(l).unwrap())
        .collect();
    assert_eq!(arch_items.len(), 1);
    assert_eq!(arch_items[0].text, "最初の覚え書き");
    assert_eq!(arch_items[0].date, "2026-10-01");
    assert_eq!(arch_items[0].list, "facts");
    assert_eq!(arch_items[0].run, run_id);
    let facts_after =
        dream::parse_items(&fs::read_to_string(vault_dir.join(dream::FACTS_FILE)).unwrap());
    assert_eq!(facts_after.len(), dream::FACTS_MAX);
    assert!(facts_after.iter().any(|i| i.text == "紅茶が大好き"));
    assert!(!d.join("stm/2026-11-04.jsonl").exists());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);

    // 手順 6 で fail_after を差し込む → facts は元に戻り archive ファイルも消え、rolled_back・失敗扱い
    let d = tmp("pr1b-8-fail");
    let vault_dir = d.join("vault");
    Store::open(&d)
        .unwrap()
        .append_turn("2026-11-04", "紅茶が大好き", "いいね")
        .unwrap();
    let vault = dream::Vault::open(&vault_dir).unwrap();
    let orig_facts = make_60_facts();
    vault.write(dream::FACTS_FILE, &orig_facts).unwrap();
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-05".into()),
        false,
        None,
        Some(vault_dir.clone()),
        &mut notes,
    )
    .unwrap();
    m.set_dream(simple_dream_asker("紅茶が大好き"), vault, &mut notes);
    let t0 = m.last_beat;
    m.tick_at(t0, true, false, &mut notes);
    assert!(m.job.is_some());
    wait_thread_finished(&m);

    // 7 put_object + 1 staged + 5 対象書き込み (summary/facts/diary/threads/head) + 6 件目 (archive) = 14 回目
    versions::Versions::fail_after(14);
    m.tick_at(t0, true, false, &mut notes);
    versions::Versions::fail_after(0);

    assert!(m.job.is_none());
    assert!(m.held_lock.is_none());
    assert!(m.failed_days.contains("2026-11-04"), "失敗に数えられる");
    assert_eq!(
        fs::read_to_string(vault_dir.join(dream::FACTS_FILE)).unwrap(),
        orig_facts,
        "あなたのこと.md が元に戻る"
    );
    let v = versions::Versions::new(&d);
    let arch_count = fs::read_dir(v.archive_dir())
        .map(|rd| rd.flatten().count())
        .unwrap_or(0);
    assert_eq!(arch_count, 0, "archive ファイルも消える");
    assert!(!d.join("summary/2026-11-04.json").exists());
    assert!(!vault_dir.join("日記/2026-11-04.md").exists());
    assert!(!vault_dir.join(dream::HEAD_FILE).exists());
    assert!(d.join("stm/2026-11-04.jsonl").exists());
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::RolledBack { .. })
    ));
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (10b): 頼みの結果が届いたあと commit_run の前に停止フラグが立つと aborted（何も書かない）。
/// なお `apply::commit_run` は停止フラグの引数を持たないため、`staged` 以降の書き込み中は停止フラグで中止されない
#[test]
fn pr1b_b8_10b_stop_before_commit_aborts_without_writing() {
    let d = tmp("pr1b-10b");
    Store::open(&d)
        .unwrap()
        .append_turn("2026-11-04", "本屋に行った", "いいね")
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
    let t0 = m.last_beat;
    m.tick_at(t0, true, false, &mut notes);
    assert!(m.job.is_some());
    wait_thread_finished(&m);

    // 結果が rx に入ったあと、commit_run が呼ばれる前に停止フラグを立てる（まだ started）
    m.stop.store(true, Ordering::SeqCst);
    m.tick_at(t0, true, false, &mut notes);
    assert!(m.job.is_none());
    assert!(m.held_lock.is_none());
    assert!(m.job_due && m.attempts.is_empty());
    assert!(!d.join("summary/2026-11-04.json").exists());
    assert!(d.join("stm/2026-11-04.jsonl").exists());
    let v = versions::Versions::new(&d);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert_eq!(
        lines.len(),
        2,
        "started → aborted のみ（staged なし）: {lines:?}"
    );
    assert!(matches!(lines[0], versions::RunLine::Started { .. }));
    assert!(matches!(lines[1], versions::RunLine::Aborted { .. }));
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// 版オンで dream なしの日次要約: started → staged → applied、生の会話は削除、objects に保存
#[test]
fn pr1b_daily_without_dream_under_versions() {
    let d = tmp("pr1b-daily");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋に行ったよ", "いいね")
        .unwrap();
    s.count_ext("2026-11-04", "cal").unwrap();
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
    let t0 = m.last_beat;
    wait_job_at(&mut m, t0, &mut notes);

    assert!(!d.join("stm/2026-11-04.jsonl").exists());
    assert!(!d.join("ext/2026-11-04.json").exists());
    let sum_bytes = fs::read(d.join("summary/2026-11-04.json")).unwrap();
    let sha = versions::sha256_hex(&sum_bytes);
    let v = versions::Versions::new(&d);
    assert_eq!(
        v.read_object(&sha).unwrap().as_deref(),
        Some(sum_bytes.as_slice())
    );
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(matches!(
        &lines[0],
        versions::RunLine::Started { kind, .. } if kind == "dream"
    ));
    assert!(matches!(&lines[1], versions::RunLine::Staged { .. }));
    assert!(matches!(&lines[2], versions::RunLine::Applied { .. }));
    let (block, _) = m.block_for("やあ").unwrap();
    assert!(block.contains("本屋で料理の本を買った。"), "{block}");
    assert!(m.held_lock.is_none());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// 版オンの週ロールアップ: 週ファイル作成と元の日次削除が 1 回で完結し、fail_after では元の日次が全部残り週ファイルも無い
#[test]
fn pr1b_rollup_week_under_versions_and_rollback_on_fail_after() {
    let _reset = FailReset;

    // 成功パス
    let d = tmp("pr1b-roll-ok");
    let s = Store::open_in(&d, true).unwrap();
    for (day, text) in [("2026-11-04", "四日の話。"), ("2026-11-05", "五日の話。")] {
        s.save_summary(&Summary {
            date: day.into(),
            text: text.into(),
            turns: 1,
            ext: None,
        })
        .unwrap();
    }
    let day4_orig = fs::read(d.join("summary/2026-11-04.json")).unwrap();
    let day5_orig = fs::read(d.join("summary/2026-11-05.json")).unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        Some(counting("週のまとめ。", calls)),
        0,
        Some("2026-11-09".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    let t0 = m.last_beat;
    wait_job_at(&mut m, t0, &mut notes);
    assert!(d.join("summary/week/2026-W45.json").exists());
    assert!(!d.join("summary/2026-11-04.json").exists());
    assert!(!d.join("summary/2026-11-05.json").exists());
    let v = versions::Versions::new(&d);
    assert_eq!(
        v.read_object(&versions::sha256_hex(&day4_orig))
            .unwrap()
            .as_deref(),
        Some(day4_orig.as_slice())
    );
    assert_eq!(
        v.read_object(&versions::sha256_hex(&day5_orig))
            .unwrap()
            .as_deref(),
        Some(day5_orig.as_slice())
    );
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(matches!(
        &lines[0],
        versions::RunLine::Started { kind, .. } if kind == "rollup-week"
    ));
    assert!(matches!(
        &lines[1],
        versions::RunLine::Staged { changes, .. } if changes.len() == 3
    ));
    assert!(matches!(
        &lines[2],
        versions::RunLine::Applied { counts, .. } if counts.get("removed") == Some(&2)
    ));
    assert!(m.held_lock.is_none());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);

    // fail_after で元の日次 2 件目の削除を失敗 → 1 件目も戻り、週ファイルも消える
    let d = tmp("pr1b-roll-fail");
    let s = Store::open_in(&d, true).unwrap();
    for (day, text) in [("2026-11-04", "四日の話。"), ("2026-11-05", "五日の話。")] {
        s.save_summary(&Summary {
            date: day.into(),
            text: text.into(),
            turns: 1,
            ext: None,
        })
        .unwrap();
    }
    let day4_orig = fs::read(d.join("summary/2026-11-04.json")).unwrap();
    let day5_orig = fs::read(d.join("summary/2026-11-05.json")).unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        Some(counting("週のまとめ。", calls)),
        0,
        Some("2026-11-09".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    let t0 = m.last_beat;
    m.tick_at(t0, true, false, &mut notes);
    assert!(m.job.is_some());
    wait_thread_finished(&m);

    // 3 put_object + 1 staged + 1 week write + 1 day4 remove + 1 day5 remove = 7 回目
    versions::Versions::fail_after(7);
    m.tick_at(t0, true, false, &mut notes);
    versions::Versions::fail_after(0);

    assert!(m.job.is_none());
    assert!(m.held_lock.is_none());
    assert!(m.failed_days.contains("2026-W45"));
    assert_eq!(
        fs::read(d.join("summary/2026-11-04.json")).unwrap(),
        day4_orig
    );
    assert_eq!(
        fs::read(d.join("summary/2026-11-05.json")).unwrap(),
        day5_orig
    );
    assert!(!d.join("summary/week/2026-W45.json").exists());
    let v = versions::Versions::new(&d);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::RolledBack { .. })
    ));
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

/// 版オンの cleanup: kind="cleanup" の回で残った日次を版へ移し .json.broken は触らない。
/// staged 途中のクラッシュ模擬は Versions::recover で before が戻る
#[test]
fn pr1b_cleanup_under_versions_and_staged_recovery() {
    let d = tmp("pr1b-cleanup");
    let s = Store::open_in(&d, true).unwrap();
    s.save_week("2026-W45", "週のまとめ。", 2).unwrap();
    for (day, text) in [
        ("2026-11-04", "四日の残り。"),
        ("2026-11-05", "五日の残り。"),
    ] {
        s.save_summary(&Summary {
            date: day.into(),
            text: text.into(),
            turns: 1,
            ext: None,
        })
        .unwrap();
    }
    let broken = d.join("summary/2026-11-06.json.broken");
    s.write_atomic(&broken, "{broken").unwrap();
    let day4_orig = fs::read(d.join("summary/2026-11-04.json")).unwrap();
    let day5_orig = fs::read(d.join("summary/2026-11-05.json")).unwrap();

    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-09".into()),
        true,
        None,
        None,
        &mut notes,
    )
    .unwrap();
    assert!(!d.join("summary/2026-11-04.json").exists());
    assert!(!d.join("summary/2026-11-05.json").exists());
    assert!(broken.exists(), ".json.broken は触らない");
    assert!(notes
        .iter()
        .any(|n| n.contains("残っていたので消した（2 件）")));
    let v = versions::Versions::new(&d);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(matches!(
        &lines[0],
        versions::RunLine::Started { kind, .. } if kind == "cleanup"
    ));
    assert!(matches!(
        &lines[1],
        versions::RunLine::Staged { changes, .. } if changes.len() == 2
    ));
    assert!(matches!(
        &lines[2],
        versions::RunLine::Applied { counts, .. } if counts.get("removed") == Some(&2)
    ));
    assert_eq!(
        v.read_object(&versions::sha256_hex(&day4_orig))
            .unwrap()
            .as_deref(),
        Some(day4_orig.as_slice())
    );
    assert_eq!(
        v.read_object(&versions::sha256_hex(&day5_orig))
            .unwrap()
            .as_deref(),
        Some(day5_orig.as_slice())
    );
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);

    // cleanup の staged 途中で落ちた置き場を recover すると、消えた 1 件目が before から復元される
    let d2 = tmp("pr1b-cleanup-rec");
    let _ = Store::open_in(&d2, true).unwrap();
    let v2 = versions::Versions::new(&d2);
    v2.ensure_dir().unwrap();
    let b1 = r#"{"date":"2026-11-04","text":"四日。"}"#.as_bytes();
    let b2 = r#"{"date":"2026-11-05","text":"五日。"}"#.as_bytes();
    let s1 = v2.put_object(b1).unwrap();
    let s2 = v2.put_object(b2).unwrap();
    // 1 件目だけ消され、2 件目は残った状態
    versions::write_verified(&d2.join("summary/2026-11-05.json"), b2, None).unwrap();
    let started = versions::RunLine::Started {
        run: "r-clean".into(),
        kind: "cleanup".into(),
        at: "2026-11-09T00:00:00+00:00".into(),
        of: None,
    };
    let staged = versions::RunLine::Staged {
        run: "r-clean".into(),
        at: "2026-11-09T00:00:01+00:00".into(),
        changes: vec![
            versions::Change {
                target: "summary:2026-11-04".into(),
                before: Some(s1),
                after: None,
            },
            versions::Change {
                target: "summary:2026-11-05".into(),
                before: Some(s2),
                after: None,
            },
        ],
    };
    versions::append_durable(&v2.runs_path(), &started.to_json_line()).unwrap();
    versions::append_durable(&v2.runs_path(), &staged.to_json_line()).unwrap();

    let lock = v2.try_lock().unwrap().unwrap();
    let mut rec_notes = Vec::new();
    assert_eq!(
        v2.recover(None, 1_795_215_000, 0, &mut rec_notes).unwrap(),
        versions::RecoverOutcome::Done
    );
    drop(lock);
    assert_eq!(fs::read(d2.join("summary/2026-11-04.json")).unwrap(), b1);
    assert_eq!(fs::read(d2.join("summary/2026-11-05.json")).unwrap(), b2);
    let rec_lines = versions::read_runs(&v2.runs_path()).unwrap();
    assert!(matches!(
        rec_lines.last(),
        Some(versions::RunLine::RolledBack { run, .. }) if run == "r-clean"
    ));
    let _ = fs::remove_dir_all(&d2);
}

/// 版オンの tidy 実行と、open_with_versions への guard 併用
#[test]
fn pr1b_tidy_under_versions_and_open_with_versions_guard() {
    let d = tmp("pr1b-tidy");
    let vault_dir = d.join("vault");
    let vault = dream::Vault::open(&vault_dir).unwrap();
    vault
        .write(
            dream::FACTS_FILE,
            "- 猫のミケがいる（[[2026-11-02]]）\n- 猫のミケが膝に乗ってくる（[[2026-11-02]]）\n- コーヒーが苦手（[[2026-11-02]]）\n- アールグレイが好き（[[2026-11-03]]）\n",
        )
        .unwrap();
    vault
        .write(
            dream::THREADS_FILE,
            "- [ ] 金曜の面接（[[2026-11-02]]）\n- [ ] 部屋の模様替え（[[2026-11-03]]）\n",
        )
        .unwrap();
    let ask: dream::Asker = Arc::new(|p: &str, _i: &str, _n, _s: &AtomicBool| {
        Ok(if p == dream::FACTS_TIDY_PROMPT {
            "分かったこと: 猫のミケがいて、膝に乗ってくる\n分かったこと: コーヒーが苦手\n分かったこと: アールグレイが好き".into()
        } else if p == dream::TIDY_PROMPT {
            "続き: 部屋の模様替え".into()
        } else {
            "相手は猫のミケと暮らしていて、部屋の模様替えを予定している。".into()
        })
    });
    let mut notes = Vec::new();
    let mut m = Memory::open_with_versions(
        &d,
        None,
        0,
        Some("2026-11-09".into()),
        false,
        None,
        Some(vault_dir.clone()),
        &mut notes,
    )
    .unwrap();
    m.set_dream(ask, vault, &mut notes);
    let t_idle = m.last_busy + TIDY_IDLE_S + 10;
    m.tidy_at = t_idle;
    m.job_due = false;
    m.tick_at(t_idle, true, false, &mut notes);
    assert!(m.job.is_some());
    assert!(m.held_lock.is_some());
    wait_current_job_at(&mut m, t_idle, &mut notes);

    assert!(m.held_lock.is_none());
    let v = versions::Versions::new(&d);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(matches!(
        &lines[0],
        versions::RunLine::Started { kind, .. } if kind == "tidy"
    ));
    assert!(matches!(&lines[1], versions::RunLine::Staged { .. }));
    assert!(matches!(
        &lines[2],
        versions::RunLine::Applied { counts, .. }
            if counts.get("facts_before") == Some(&4)
                && counts.get("facts_after") == Some(&3)
                && counts.get("threads_dropped") == Some(&1)
    ));
    assert_eq!(
        dream::parse_items(&fs::read_to_string(vault_dir.join(dream::FACTS_FILE)).unwrap()).len(),
        3
    );
    assert!(m.head.as_deref().is_some_and(|h| h.contains("猫のミケ")));
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);

    // open_with_versions と guard の併用: 窓内では始めず、走っている途中で窓に入ると aborted
    use std::sync::atomic::AtomicI64;
    let d2 = tmp("pr1b-ver-guard");
    Store::open(&d2)
        .unwrap()
        .append_turn("2026-11-04", "本屋", "うん")
        .unwrap();
    let off = 9 * 3600;
    let clock = Arc::new(AtomicI64::new(unix_hm("2026-11-05", 3, 0, off)));
    let tight = Arc::new(AtomicBool::new(false));
    let g = guard_with(
        vec![crate::ext::QuietSpan::parse("01:00-06:00").unwrap()],
        Some(20),
        None,
        None,
        off,
        clock.clone(),
        tight,
    );
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut notes = Vec::new();
    let mut m2 = Memory::open_with_versions(
        &d2,
        Some(stoppable(calls)),
        off,
        Some("2026-11-05".into()),
        false,
        Some(g),
        None,
        &mut notes,
    )
    .unwrap();
    let t0 = m2.last_beat;
    m2.tick_at(t0, true, false, &mut notes);
    assert!(m2.job.is_none(), "窓の中では始めない");

    clock.store(unix_hm("2026-11-05", 12, 0, off), Ordering::SeqCst);
    m2.tick_at(t0, true, false, &mut notes);
    assert!(m2.job.is_some());
    assert!(m2.held_lock.is_some());

    clock.store(unix_hm("2026-11-05", 2, 0, off), Ordering::SeqCst);
    wait_current_job_at(&mut m2, t0, &mut notes);
    assert!(m2.held_lock.is_none());
    assert!(m2.job_due && m2.attempts.is_empty());
    let v2 = versions::Versions::new(&d2);
    let lines = versions::read_runs(&v2.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(versions::RunLine::Aborted { .. })
    ));
    m2.finish(&mut notes);
    let _ = fs::remove_dir_all(&d2);
}

/// 既定オフのバイト同一確認: dream + rollup でも versions/ は作られず版ログも出ない
#[test]
fn pr1b_default_off_dream_and_rollup_create_no_versions() {
    let d = tmp("pr1b-off");
    let vault_dir = d.join("vault");
    let s = Store::open_in(&d, true).unwrap();
    // 2026-11-08（日曜、2026-W45）は 2026-11-09 から 1 日前なので expire されず、要約後に 2026-W45 へ縮まる
    s.append_turn("2026-11-08", "紅茶が好き", "いいね").unwrap();
    let vault = dream::Vault::open(&vault_dir).unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut notes = Vec::new();
    let mut m = Memory::open(
        &d,
        Some(counting("週のまとめ。", calls)),
        0,
        Some("2026-11-09".into()),
        true,
        &mut notes,
    )
    .unwrap();
    m.set_dream(simple_dream_asker("紅茶が好き"), vault, &mut notes);
    let t0 = m.last_beat;
    wait_job_at(&mut m, t0, &mut notes);

    assert!(
        !d.join("versions").exists(),
        "オフなら versions/ を作らない"
    );
    assert!(vault_dir.join("日記/2026-11-08.md").exists());
    assert!(vault_dir.join(dream::FACTS_FILE).exists());
    assert!(d.join("summary/week/2026-W45.json").exists());
    assert!(
        notes.iter().all(|n| !n.contains("記憶（版）")),
        "版オフ時は版のログを出さない: {notes:?}"
    );
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn reflect_counts_reactions_without_text() {
    let d = tmp("reflect");
    let mut notes = Vec::new();
    let mut m = Memory::open(&d, None, 0, Some("2026-11-18".into()), false, &mut notes).unwrap();
    // 既定オフ: 印のフォルダは作らない
    m.record_turn("明日の天気を教えて", "晴れみたい", &mut notes);
    assert!(!d.join(reflect::SIG_DIR).exists());

    m.set_reflect(true, &mut notes);
    m.record_turn("明日の天気を教えて", "晴れみたい", &mut notes);
    m.note_barged(&mut notes);
    m.record_turn("違う、明後日の天気を教えて", "明後日は雨", &mut notes);
    m.record_turn("ありがとう", "どういたしまして", &mut notes);
    m.note_asked_back(&mut notes);
    let c = m.store.read_sig("2026-11-18");
    use reflect::Sig::*;
    assert_eq!(
        [Replied, Continued, Thanked, Barged, Rephrased, Denied, AskedBack].map(|s| c.get(s)),
        [3, 2, 1, 1, 1, 1, 1]
    );
    assert_eq!(mode_of(&d.join(reflect::SIG_DIR)), Some(0o700));
    assert_eq!(mode_of(&d.join("sig/2026-11-18.json")), Some(0o600));
    let body = fs::read_to_string(d.join("sig/2026-11-18.json")).unwrap();
    assert!(!body.contains("天気") && !body.contains("ありがとう"), "本文は持たない: {body}");
    assert!(
        notes.iter().any(|n| n == "記憶: 会話の印（続いた・否定された・言い直された）"),
        "{notes:?}"
    );
    // 週のふりかえりの節（2026-11-18 は 2026-W47）
    let w = reflect::week_section(&m.store, "2026-W47").unwrap();
    assert!(w.starts_with("返事 3 回。続いた 2（66%）"), "{w}");
    assert!(w.contains("1 日分"), "{w}");
    assert!(reflect::week_section(&m.store, "2026-W46").is_none());
    // 要約の後に会話を消しても数は残る。wipe では消える
    m.store.remove_day_raw("2026-11-18");
    assert_eq!(m.store.read_sig("2026-11-18").get(Replied), 3);
    m.store.wipe();
    assert!(m.store.read_sig("2026-11-18").is_empty());
}
