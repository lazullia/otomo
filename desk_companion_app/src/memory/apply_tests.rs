use std::sync::atomic::AtomicBool;

use super::super::store::{make_private_dir, Store};
use super::super::versions::{read_runs, sha256_hex, write_verified, RecoverOutcome, RunState};
use super::*;

struct FailReset;
impl Drop for FailReset {
    fn drop(&mut self) {
        Versions::fail_after(0);
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dc-apply-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    make_private_dir(&d).unwrap();
    d
}

fn setup_env(name: &str) -> (PathBuf, PathBuf, Versions) {
    let d = tmp(name);
    let _ = Store::open_in(&d, true).unwrap();
    let vault = d.join("vault");
    dream::Vault::open(&vault).unwrap();
    let v = Versions::new(&d);
    v.ensure_dir().unwrap();
    (d, vault, v)
}

fn latest_run_state(v: &Versions, run_id: &str) -> Option<RunState> {
    read_runs(&v.runs_path())
        .unwrap()
        .into_iter()
        .filter(|l| l.run_id() == Some(run_id))
        .filter_map(|l| l.state())
        .next_back()
}

fn read_opt(p: &Path) -> Option<Vec<u8>> {
    match fs::read(p) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("unexpected read err: {e}"),
    }
}

#[test]
fn new_run_id_format_and_avoids_collisions() {
    let (d, _vault, v) = setup_env("run-id");
    let now = 1_795_212_000; // 2026-11-21T07:00:00+09:00
    let off = 9 * 3600;
    let id1 = new_run_id(now, off, &v);
    assert_eq!(id1.len(), 18, "{id1}");
    assert!(id1.starts_with("20261121-0700-"), "{id1}");
    assert!(id1[14..]
        .bytes()
        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));

    // 既存 runs.jsonl や archive/<run>.jsonl と同じ id は返さない
    let started = RunLine::Started {
        run: id1.clone(),
        kind: "dream".into(),
        at: versions::format_at(now, off),
        of: None,
    };
    versions::append_durable(&v.runs_path(), &started.to_json_line()).unwrap();
    let id2 = new_run_id(now, off, &v);
    assert_ne!(id1, id2);
    write_verified(&v.archive_dir().join(format!("{id2}.jsonl")), b"{}\n", None).unwrap();
    let id3 = new_run_id(now, off, &v);
    assert_ne!(id2, id3);
    assert_ne!(id1, id3);

    let _ = fs::remove_dir_all(&d);
}

#[test]
fn start_run_errors_without_appending_when_target_unreadable() {
    let (d, vault, v) = setup_env("start-err");
    // 保管庫の場所にディレクトリを作って読み取り失敗を誘う
    let bad = vault.join("あなたのこと.md");
    make_private_dir(&bad).unwrap();
    let err = start_run(
        &v,
        Some(&vault),
        "dream",
        None,
        &[vault_target(dream::FACTS_FILE)],
        1_795_212_000,
        9 * 3600,
    )
    .unwrap_err();
    assert!(err.contains("読めない"), "{err}");
    assert!(!v.runs_path().exists(), "失敗時は started を足さない");

    // 正常に開始して abort_run で中止できる
    let _ = fs::remove_dir(&bad);
    let started = start_run(
        &v,
        Some(&vault),
        "dream",
        None,
        &[vault_target(dream::FACTS_FILE)],
        1_795_212_000,
        9 * 3600,
    )
    .unwrap();
    assert_eq!(latest_run_state(&v, &started.run), Some(RunState::Started));
    abort_run(&v, &started.run, 1_795_212_005, 9 * 3600).unwrap();
    assert_eq!(latest_run_state(&v, &started.run), Some(RunState::Aborted));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn noop_commit_skips_staged_and_appends_applied() {
    let (d, vault, v) = setup_env("noop");
    let body = "# あなたのこと\n\n- 猫を飼っている（[[2026-11-20]]）\n";
    let facts_path = vault.join(dream::FACTS_FILE);
    write_verified(&facts_path, body.as_bytes(), None).unwrap();

    let now = 1_795_212_000;
    let off = 9 * 3600;
    let started = start_run(
        &v,
        Some(&vault),
        "tidy",
        None,
        &[vault_target(dream::FACTS_FILE)],
        now,
        off,
    )
    .unwrap();
    let mut counts = BTreeMap::new();
    counts.insert("facts_before".into(), 1);
    counts.insert("facts_after".into(), 1);
    let mut notes = Vec::new();
    let out = commit_run(
        &v,
        Some(&vault),
        &started,
        CommitPlan {
            planned: vec![Planned {
                target: vault_target(dream::FACTS_FILE),
                body: Some(body.into()),
            }],
            archive_body: None,
            counts: counts.clone(),
        },
        now + 1,
        off,
        &mut notes,
    );
    assert_eq!(out, Outcome::Applied);
    let lines = read_runs(&v.runs_path()).unwrap();
    assert_eq!(lines.len(), 2, "started と applied のみ（staged なし）");
    assert!(matches!(
        &lines[1],
        RunLine::Applied { run, counts: c, .. } if run == &started.run && c == &counts
    ));
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (7): 案を作っている間にファイルが変わると aborted（何も書かない）。
/// 手順 6 の直前に変わると Expect 不一致で rolled_back になり、書き換えた中身がディスクにも版にも残る
#[test]
fn b8_7_concurrent_edit_during_plan_aborts_and_before_step6_rolls_back_keeping_owner() {
    let (d, vault, v) = setup_env("b8-7");
    let facts_t = vault_target(dream::FACTS_FILE);
    let head_t = vault_target(dream::HEAD_FILE);
    let facts_p = vault.join(dream::FACTS_FILE);
    let head_p = vault.join(dream::HEAD_FILE);
    let facts_orig = "# あなたのこと\n\n- 猫を飼っている（[[2026-11-20]]）\n";
    let head_orig = dream::head_md("2026-11-20", "前の頭の中。");
    write_verified(&facts_p, facts_orig.as_bytes(), None).unwrap();
    write_verified(&head_p, head_orig.as_bytes(), None).unwrap();

    let now = 1_795_212_000;
    let off = 9 * 3600;

    // (a) 案を作っている間にオーナーが書き換え → 手順 4/5 で aborted、対象に何も書かない
    let started1 = start_run(
        &v,
        Some(&vault),
        "dream",
        None,
        &[facts_t.clone(), head_t.clone()],
        now,
        off,
    )
    .unwrap();
    let owner_edit1 = "# あなたのこと\n\n- オーナーが案の途中で足した行\n";
    write_verified(&facts_p, owner_edit1.as_bytes(), None).unwrap();

    let mut notes = Vec::new();
    let out1 = commit_run(
        &v,
        Some(&vault),
        &started1,
        CommitPlan {
            planned: vec![
                Planned {
                    target: facts_t.clone(),
                    body: Some("# あなたのこと\n\n- 整理後の行（[[2026-11-21]]）\n".into()),
                },
                Planned {
                    target: head_t.clone(),
                    body: Some(dream::head_md("2026-11-21", "新しい頭の中。")),
                },
            ],
            archive_body: None,
            counts: BTreeMap::new(),
        },
        now + 5,
        off,
        &mut notes,
    );
    assert!(matches!(out1, Outcome::Aborted(_)), "{out1:?}");
    assert_eq!(latest_run_state(&v, &started1.run), Some(RunState::Aborted));
    assert_eq!(fs::read_to_string(&facts_p).unwrap(), owner_edit1);
    assert_eq!(
        fs::read_to_string(&head_p).unwrap(),
        head_orig,
        "ほかの対象にも何も書かない"
    );

    // (b) 手順 5（staged）と手順 6 の書き込みの直前でオーナーが 2 つ目の対象を書き換え
    // → 1 つ目は before に戻り、2 つ目はオーナーの編集がディスクにも objects にも kept にも残る
    let started2 = start_run(
        &v,
        Some(&vault),
        "dream",
        None,
        &[head_t.clone(), facts_t.clone()],
        now + 10,
        off,
    )
    .unwrap();
    let owner_edit2 = "# あなたのこと\n\n- 手順6直前のオーナー編集\n";
    let facts_t_match = facts_t.clone();
    let mut hook = |target: &str, path: &Path| {
        if target == facts_t_match {
            write_verified(path, owner_edit2.as_bytes(), None).unwrap();
        }
    };
    let out2 = commit_run_inner(
        &v,
        Some(&vault),
        &started2,
        CommitPlan {
            planned: vec![
                Planned {
                    target: head_t.clone(),
                    body: Some(dream::head_md("2026-11-21", "一度書かれて戻る頭の中。")),
                },
                Planned {
                    target: facts_t.clone(),
                    body: Some(
                        "# あなたのこと\n\n- 上書きされるはずだった行（[[2026-11-21]]）\n".into(),
                    ),
                },
            ],
            archive_body: None,
            counts: BTreeMap::new(),
        },
        now + 15,
        off,
        &mut notes,
        Some(&mut hook),
    );
    assert!(matches!(out2, Outcome::RolledBack(_)), "{out2:?}");
    assert_eq!(
        fs::read_to_string(&head_p).unwrap(),
        head_orig,
        "1 つ目の対象は before に戻る"
    );
    assert_eq!(
        fs::read_to_string(&facts_p).unwrap(),
        owner_edit2,
        "オーナーが直前に書いた中身は上書きされない"
    );
    let owner_sha = sha256_hex(owner_edit2.as_bytes());
    assert_eq!(
        v.read_object(&owner_sha).unwrap().as_deref(),
        Some(owner_edit2.as_bytes()),
        "オーナーの中身が objects に残る"
    );
    let lines = read_runs(&v.runs_path()).unwrap();
    assert!(matches!(
        lines.last(),
        Some(RunLine::RolledBack { run, kept, .. })
            if run == &started2.run
                && kept.iter().any(|k| k.target == facts_t && k.sha == owner_sha)
    ));
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (8) / (8b) / (8c): FACTS_MAX の切り落とし（日付あり・日付なし・未来日・[[メモ]] 印）が
/// validate_plan を通って archive/<run>.jsonl に入り、手順 6 の途中失敗で両方とも戻る
#[test]
fn b8_8_8b_8c_facts_cuts_archive_and_rollback_on_step6_failure() {
    let _guard = FailReset;
    let (d, vault, v) = setup_env("b8-8");
    let facts_t = vault_target(dream::FACTS_FILE);
    let facts_p = vault.join(dream::FACTS_FILE);

    // 元のファイルに 60 件（先頭 3 件: 日付なし / 未来日 / [[メモ]] 印）
    let mut lines = vec![
        "# あなたのこと".to_string(),
        String::new(),
        "- オーナーが足した日付なしの行".to_string(),
        "- オーナーの先の予定（[[2099-01-01]]）".to_string(),
        "- オーナーの印つき行（[[メモ]]）".to_string(),
    ];
    for i in 3..dream::FACTS_MAX {
        lines.push(format!("- 元の覚え書き番号{i}（[[2026-11-01]]）"));
    }
    let orig_md = format!("{}\n", lines.join("\n"));
    write_verified(&facts_p, orig_md.as_bytes(), None).unwrap();

    let new_facts: Vec<String> = (0..3)
        .map(|i| format!("新しく分かったこと番号{i}"))
        .collect();
    let (merged_md, added, cut_facts) = dream::merge_facts_cut(&orig_md, &new_facts, "2026-11-21");
    assert_eq!(added, 3);
    assert_eq!(cut_facts.len(), 3);
    assert_eq!(cut_facts[0].date, "");
    assert_eq!(cut_facts[1].date, "2099-01-01");
    assert_eq!(cut_facts[2].date, "メモ");

    let now = 1_795_212_000;
    let off = 9 * 3600;
    let at = versions::format_at(now, off);
    let started = start_run(
        &v,
        Some(&vault),
        "dream",
        None,
        std::slice::from_ref(&facts_t),
        now,
        off,
    )
    .unwrap();

    let validated = validate_plan(
        &started.run,
        "2026-11-21",
        &at,
        vec![Planned {
            target: facts_t.clone(),
            body: Some(merged_md.clone()),
        }],
        &[Cut {
            list: "facts",
            items: cut_facts.clone(),
        }],
        &|t| (t == facts_t).then(|| orig_md.clone()),
    );
    assert_eq!(validated.planned.len(), 1, "{:?}", validated.notes);
    assert_eq!(validated.archive.len(), 3);
    assert_eq!(validated.archive[0].date, "", "8b: 日付なしは空のまま");
    assert_eq!(
        validated.archive[1].date, "2099-01-01",
        "8c: 未来日はそのまま"
    );
    assert_eq!(
        validated.archive[2].date, "メモ",
        "8c: [[メモ]] 印もそのまま"
    );
    assert!(validated
        .archive
        .iter()
        .all(|a| a.list == "facts" && a.run == started.run && a.dropped_at == at));

    let arch_body = archive_jsonl(&validated.archive).unwrap();
    let mut notes = Vec::new();
    let out = commit_run(
        &v,
        Some(&vault),
        &started,
        CommitPlan {
            planned: validated.planned,
            archive_body: Some(arch_body.clone()),
            counts: BTreeMap::new(),
        },
        now + 1,
        off,
        &mut notes,
    );
    assert_eq!(out, Outcome::Applied);
    assert_eq!(fs::read_to_string(&facts_p).unwrap(), merged_md);
    let arch_path = v.archive_dir().join(format!("{}.jsonl", started.run));
    assert_eq!(fs::read_to_string(&arch_path).unwrap(), arch_body);

    // 手順 6 の 2 ファイル目（archive）書き込みで失敗 → facts も archive も元の状態へ戻る（rolled_back）
    write_verified(&facts_p, orig_md.as_bytes(), None).unwrap();
    let started2 = start_run(
        &v,
        Some(&vault),
        "dream",
        None,
        std::slice::from_ref(&facts_t),
        now + 10,
        off,
    )
    .unwrap();
    let validated2 = validate_plan(
        &started2.run,
        "2026-11-21",
        &versions::format_at(now + 10, off),
        vec![Planned {
            target: facts_t.clone(),
            body: Some(merged_md.clone()),
        }],
        &[Cut {
            list: "facts",
            items: cut_facts,
        }],
        &|t| (t == facts_t).then(|| orig_md.clone()),
    );
    let arch_body2 = archive_jsonl(&validated2.archive).unwrap();
    let arch_path2 = v.archive_dir().join(format!("{}.jsonl", started2.run));
    // put_object: orig_md / merged_md は既存 object で書き込み 0 回、arch_body2 は 1 回（新規 run id）、
    // staged append: 2 回目、facts 書き込み: 3 回目、archive 書き込み: 4 回目 → 4 回目で失敗させる
    Versions::fail_after(4);
    let out2 = commit_run(
        &v,
        Some(&vault),
        &started2,
        CommitPlan {
            planned: validated2.planned,
            archive_body: Some(arch_body2),
            counts: BTreeMap::new(),
        },
        now + 11,
        off,
        &mut notes,
    );
    Versions::fail_after(0);
    assert!(matches!(out2, Outcome::RolledBack(_)), "{out2:?}");
    assert_eq!(
        latest_run_state(&v, &started2.run),
        Some(RunState::RolledBack)
    );
    assert_eq!(
        fs::read_to_string(&facts_p).unwrap(),
        orig_md,
        "facts が元に戻る"
    );
    assert!(!arch_path2.exists(), "archive ファイルも消える");
    let _ = fs::remove_dir_all(&d);
}

/// B-8 (10c): 手順 3 のすべての条件（覚え書き・日記・頭の中・週/月の要約・日本語・字数・ログ非漏洩）
#[test]
fn b8_10c_validate_plan_all_rules() {
    let facts_t = vault_target(dream::FACTS_FILE);
    let threads_t = vault_target(dream::THREADS_FILE);
    let head_t = vault_target(dream::HEAD_FILE);
    let diary_t = vault_target("日記/2026-11-20.md");
    let week_note_t = vault_target("週/2026-W46.md");
    let daily_sum_t = summary_target("2026-11-20");
    let week_sum_t = summary_target("2026-W46");
    let month_sum_t = summary_target("2026-10");

    // 元のファイル: 日付なし・未来日・* 箇条書き・半角括弧・[[メモ]] 印
    let cur_facts = "# あなたのこと\n\n\
        - オーナーが足した行\n\
        * 未来の約束 ([[2099-05-01]])\n\
        - 古いメモ（[[メモ]]）\n\
        - 猫のミケがいる（[[2026-11-02]]）\n";
    let cur_threads = "# 続きの話\n\n* [ ] オーナーの予定 ([[2099-06-01]])\n";

    // 1) 正しい書き込みはすべて通る（日付・書き方の正規化・done 変化・tidy 言い換えによる元日付引き継ぎ）
    let good_facts = "# あなたのこと\n\n\
        - オーナーが足した行\n\
        - 未来の約束（[[2099-05-01]]）\n\
        - 古いメモ（[[メモ]]）\n\
        - 猫のミケと暮らしている（[[2026-11-02]]）\n\
        - 言い換えた約束（[[2099-05-01]]）\n\
        - 朝は紅茶派（[[2026-11-20]]）\n";
    let good_threads = "# 続きの話\n\n- [x] オーナーの予定（[[2099-06-01]]）\n- [ ] 歯医者の予約（[[2026-11-20]]）\n";
    let good_diary = dream::diary_md(
        "2026-11-20",
        &dream::Extract {
            diary: "猫のミケの話を2026-11-20にした。".into(),
            facts: vec!["朝は紅茶派".into()],
            open: vec!["歯医者の予約".into()],
            closed: Vec::new(),
            summary: "紅茶と歯医者の話。".into(),
        },
        2,
    );
    let good_head = dream::head_md("2026-11-20", "相手は朝は紅茶派で、歯医者の予約がある。");
    let good_week_note = dream::week_md(
        "2026-W46",
        &[
            ("2026-11-10".into(), "紅茶を飲んだ。".into()),
            ("2026-11-12".into(), "散歩をした。".into()),
        ],
        &(
            "穏やかな週だった。".into(),
            "紅茶がおいしかった".into(),
            String::new(),
        ),
        Some("返事 3 回。続いた 2（66%）・お礼 0（0%）。割り込まれた 0（0%）・言い直された 0（0%）・否定された 0（0%）・聞き返した 0（0%）"),
    );
    let good_daily_sum =
        serde_json::json!({"date": "2026-11-20", "text": "紅茶と歯医者の話。"}).to_string();
    let good_week_sum =
        serde_json::json!({"id": "2026-W46", "text": "紅茶と散歩を楽しんだ週だった。"}).to_string();
    let good_month_sum =
        serde_json::json!({"id": "2026-10", "text": "落ち着いた一か月だった。"}).to_string();

    let cur_fn = |t: &str| -> Option<String> {
        if t == facts_t {
            Some(cur_facts.to_string())
        } else if t == threads_t {
            Some(cur_threads.to_string())
        } else {
            None
        }
    };

    let v_ok = validate_plan(
        "20261120-0700-aa01",
        "2026-11-20",
        "2026-11-20T07:00:00+09:00",
        vec![
            Planned {
                target: facts_t.clone(),
                body: Some(good_facts.into()),
            },
            Planned {
                target: threads_t.clone(),
                body: Some(good_threads.into()),
            },
            Planned {
                target: diary_t.clone(),
                body: Some(good_diary),
            },
            Planned {
                target: head_t.clone(),
                body: Some(good_head),
            },
            Planned {
                target: week_note_t.clone(),
                body: Some(good_week_note),
            },
            Planned {
                target: daily_sum_t.clone(),
                body: Some(good_daily_sum),
            },
            Planned {
                target: week_sum_t.clone(),
                body: Some(good_week_sum),
            },
            Planned {
                target: month_sum_t.clone(),
                body: Some(good_month_sum),
            },
        ],
        &[],
        &cur_fn,
    );
    assert_eq!(
        v_ok.planned.len(),
        8,
        "正しい対象は全部通る: {:?}",
        v_ok.notes
    );
    assert!(v_ok.notes.is_empty());

    // 2) 外れるケース: 未来日を作った覚え書き・不正な日付・週/月要約の日付行・中国語・空・字数超え
    let canary = "ひみつのきゃなりー文";
    let bad_future_facts =
        format!("# あなたのこと\n\n- オーナーが足した行\n- {canary}（[[2026-11-21]]）\n");
    let bad_invalid_date_threads = format!("# 続きの話\n\n- [ ] {canary}（[[2026-02-30]]）\n");
    let bad_week_date_label = serde_json::json!({
        "id": "2026-W46",
        "text": format!("2026-11-12: {canary}の話。")
    })
    .to_string();
    let bad_month_date_label = serde_json::json!({
        "id": "2026-10",
        "text": format!("2026-W41: {canary}のまとめ。")
    })
    .to_string();
    let bad_zh_head = dream::head_md("2026-11-20", &format!("{canary}找到了。"));
    let bad_long_diary = format!(
        "---\ndate: 2026-11-20\n---\n# 2026-11-20\n\n{}\n",
        "あ".repeat(2001)
    );
    let bad_long_daily =
        serde_json::json!({"date": "2026-11-20", "text": "あ".repeat(SUMMARY_CHARS + 1)})
            .to_string();

    let v_bad = validate_plan(
        "20261120-0700-aa02",
        "2026-11-20",
        "2026-11-20T07:00:00+09:00",
        vec![
            Planned {
                target: facts_t.clone(),
                body: Some(bad_future_facts),
            },
            Planned {
                target: threads_t.clone(),
                body: Some(bad_invalid_date_threads),
            },
            Planned {
                target: week_sum_t.clone(),
                body: Some(bad_week_date_label),
            },
            Planned {
                target: month_sum_t.clone(),
                body: Some(bad_month_date_label),
            },
            Planned {
                target: head_t.clone(),
                body: Some(bad_zh_head),
            },
            Planned {
                target: diary_t.clone(),
                body: Some(bad_long_diary),
            },
            Planned {
                target: daily_sum_t.clone(),
                body: Some(bad_long_daily),
            },
            Planned {
                target: week_note_t.clone(),
                body: Some("   ".into()),
            },
        ],
        &[],
        &cur_fn,
    );
    assert!(
        v_bad.planned.is_empty(),
        "すべて外れる: {:?}",
        v_bad.planned
    );
    assert_eq!(v_bad.notes.len(), 8);
    assert!(
        v_bad.notes.iter().all(|n| !n.contains(canary)),
        "記録行に本文を出さない: {:?}",
        v_bad.notes
    );
}

/// B-8 (10d): 切り落としの組の規則（両方向）と、組の外の対象の独立性
#[test]
fn b8_10d_cut_pair_rule_both_directions() {
    let facts_t = vault_target(dream::FACTS_FILE);
    let threads_t = vault_target(dream::THREADS_FILE);
    let head_t = vault_target(dream::HEAD_FILE);

    let cur_facts =
        "# あなたのこと\n\n- 古い事実（[[2026-11-01]]）\n- 残る事実（[[2026-11-02]]）\n";
    let cur_threads =
        "# 続きの話\n\n- [x] 古い済んだ話（[[2026-11-01]]）\n- [ ] 残る話（[[2026-11-02]]）\n";
    let good_facts =
        "# あなたのこと\n\n- 残る事実（[[2026-11-02]]）\n- 新しい事実（[[2026-11-20]]）\n";
    let bad_facts =
        "# あなたのこと\n\n- 残る事実（[[2026-11-02]]）\n- 未来の事実（[[2099-01-01]]）\n";
    let good_threads = "# 続きの話\n\n- [ ] 残る話（[[2026-11-02]]）\n";
    let good_head = dream::head_md("2026-11-20", "残る話が気になっている。");

    let cur_fn = |t: &str| -> Option<String> {
        if t == facts_t {
            Some(cur_facts.to_string())
        } else if t == threads_t {
            Some(cur_threads.to_string())
        } else {
            None
        }
    };

    // 方向 1: あなたのこと.md だけ外れる → facts の archive 行も入らず、threads と head は通る
    let v1 = validate_plan(
        "r-10d-1",
        "2026-11-20",
        "2026-11-20T07:00:00+09:00",
        vec![
            Planned {
                target: facts_t.clone(),
                body: Some(bad_facts.into()),
            },
            Planned {
                target: threads_t.clone(),
                body: Some(good_threads.into()),
            },
            Planned {
                target: head_t.clone(),
                body: Some(good_head.clone()),
            },
        ],
        &[
            Cut {
                list: "facts",
                items: vec![dream::Item {
                    done: false,
                    text: "古い事実".into(),
                    date: "2026-11-01".into(),
                }],
            },
            Cut {
                list: "threads",
                items: vec![dream::Item {
                    done: true,
                    text: "古い済んだ話".into(),
                    date: "2026-11-01".into(),
                }],
            },
        ],
        &cur_fn,
    );
    assert!(!v1.planned.iter().any(|p| p.target == facts_t));
    assert!(v1.planned.iter().any(|p| p.target == threads_t));
    assert!(v1.planned.iter().any(|p| p.target == head_t));
    assert_eq!(v1.archive.len(), 1);
    assert_eq!(v1.archive[0].list, "threads");

    // 方向 2: archive の facts 行だけ外れる（元のファイルに無い項目）→ あなたのこと.md も書かれない
    let v2 = validate_plan(
        "r-10d-2",
        "2026-11-20",
        "2026-11-20T07:00:00+09:00",
        vec![
            Planned {
                target: facts_t.clone(),
                body: Some(good_facts.into()),
            },
            Planned {
                target: head_t.clone(),
                body: Some(good_head),
            },
        ],
        &[Cut {
            list: "facts",
            items: vec![dream::Item {
                done: false,
                text: "元のファイルに存在しない項目".into(),
                date: "2026-11-01".into(),
            }],
        }],
        &cur_fn,
    );
    assert!(
        !v2.planned.iter().any(|p| p.target == facts_t),
        "archive 側が外れたら元のファイルも書かない"
    );
    assert!(
        v2.planned.iter().any(|p| p.target == head_t),
        "組の外は通る"
    );
    assert!(v2.archive.is_empty());
    assert!(archive_jsonl(&v2.archive).is_none());
}

/// B-8 (2b): fail_after(n) を 0 から完了まで全ステップで通し、毎回すべての対象が整合し回復できることを確かめる
#[test]
fn b8_2b_fail_after_every_step_preserves_consistency() {
    let _guard = FailReset;
    let now = 1_795_212_000;
    let off = 9 * 3600;
    let at = versions::format_at(now, off);

    let facts_t = vault_target(dream::FACTS_FILE);
    let head_t = vault_target(dream::HEAD_FILE);
    let del_sum_t = summary_target("2026-11-10");
    let new_sum_t = summary_target("2026-11-20");

    let facts_before = "# あなたのこと\n\n- 古い項目（[[2026-11-01]]）\n";
    let facts_after = "# あなたのこと\n\n- 新しい項目（[[2026-11-20]]）\n";
    let head_after = dream::head_md("2026-11-20", "新しい頭の中。");
    let del_sum_before = r#"{"date":"2026-11-10","text":"消す要約。"}"#;
    let new_sum_after = r#"{"date":"2026-11-20","text":"新しい要約。"}"#;

    let mut reached_applied_cleanly = false;
    for n in 0..=40 {
        let (d, vault, v) = setup_env(&format!("b8-2b-{n}"));
        let facts_p = vault.join(dream::FACTS_FILE);
        let head_p = vault.join(dream::HEAD_FILE);
        let del_sum_p = v.target_path(&del_sum_t, Some(&vault)).unwrap();
        let new_sum_p = v.target_path(&new_sum_t, Some(&vault)).unwrap();
        write_verified(&facts_p, facts_before.as_bytes(), None).unwrap();
        write_verified(&del_sum_p, del_sum_before.as_bytes(), None).unwrap();

        let candidates = vec![
            facts_t.clone(),
            head_t.clone(),
            del_sum_t.clone(),
            new_sum_t.clone(),
        ];

        Versions::fail_after(n);
        let start_res = start_run(&v, Some(&vault), "dream", None, &candidates, now, off);
        match start_res {
            Err(_) => {
                Versions::fail_after(0);
                // 開始に失敗: 対象は元のまま、runs.jsonl にも残らない
                assert_eq!(read_opt(&facts_p).as_deref(), Some(facts_before.as_bytes()));
                assert_eq!(read_opt(&head_p), None);
                assert_eq!(
                    read_opt(&del_sum_p).as_deref(),
                    Some(del_sum_before.as_bytes())
                );
                assert_eq!(read_opt(&new_sum_p), None);
                assert!(read_runs(&v.runs_path()).unwrap().is_empty());
            }
            Ok(started) => {
                let arch_p = v.archive_dir().join(format!("{}.jsonl", started.run));
                let arch_item = ArchiveItem {
                    text: "古い項目".into(),
                    date: "2026-11-01".into(),
                    dropped_at: at.clone(),
                    run: started.run.clone(),
                    list: "facts".into(),
                };
                let arch_body = archive_jsonl(&[arch_item]).unwrap();
                let mut notes = Vec::new();
                let outcome = commit_run(
                    &v,
                    Some(&vault),
                    &started,
                    CommitPlan {
                        planned: vec![
                            Planned {
                                target: facts_t.clone(),
                                body: Some(facts_after.into()),
                            },
                            Planned {
                                target: head_t.clone(),
                                body: Some(head_after.clone()),
                            },
                            Planned {
                                target: del_sum_t.clone(),
                                body: None,
                            },
                            Planned {
                                target: new_sum_t.clone(),
                                body: Some(new_sum_after.into()),
                            },
                        ],
                        archive_body: Some(arch_body.clone()),
                        counts: BTreeMap::new(),
                    },
                    now + 1,
                    off,
                    &mut notes,
                );
                Versions::fail_after(0);

                match outcome {
                    Outcome::Applied => {
                        assert_eq!(latest_run_state(&v, &started.run), Some(RunState::Applied));
                        assert_eq!(read_opt(&facts_p).as_deref(), Some(facts_after.as_bytes()));
                        assert_eq!(read_opt(&head_p).as_deref(), Some(head_after.as_bytes()));
                        assert_eq!(read_opt(&del_sum_p), None);
                        assert_eq!(
                            read_opt(&new_sum_p).as_deref(),
                            Some(new_sum_after.as_bytes())
                        );
                        assert_eq!(read_opt(&arch_p).as_deref(), Some(arch_body.as_bytes()));
                        if n > 0 {
                            reached_applied_cleanly = true;
                        }
                    }
                    Outcome::Aborted(_) | Outcome::RolledBack(_) => {
                        let st = latest_run_state(&v, &started.run);
                        assert!(
                            matches!(st, Some(RunState::Aborted | RunState::RolledBack)),
                            "n={n}: {st:?}"
                        );
                        assert_eq!(
                            read_opt(&facts_p).as_deref(),
                            Some(facts_before.as_bytes()),
                            "n={n}"
                        );
                        assert_eq!(read_opt(&head_p), None, "n={n}");
                        assert_eq!(
                            read_opt(&del_sum_p).as_deref(),
                            Some(del_sum_before.as_bytes()),
                            "n={n}"
                        );
                        assert_eq!(read_opt(&new_sum_p), None, "n={n}");
                        assert_eq!(read_opt(&arch_p), None, "n={n}");
                    }
                    Outcome::Failed(_) => {
                        let st = latest_run_state(&v, &started.run);
                        assert!(
                            matches!(st, Some(RunState::Started | RunState::Staged)),
                            "n={n}: {st:?}"
                        );
                        let _lock = v.try_lock().unwrap().unwrap();
                        let mut rec_notes = Vec::new();
                        assert_eq!(
                            v.recover(Some(&vault), now + 2, off, &mut rec_notes)
                                .unwrap(),
                            RecoverOutcome::Done
                        );
                        let final_st = latest_run_state(&v, &started.run);
                        match final_st {
                            Some(RunState::Applied) => {
                                assert_eq!(
                                    read_opt(&facts_p).as_deref(),
                                    Some(facts_after.as_bytes()),
                                    "n={n}"
                                );
                                assert_eq!(
                                    read_opt(&head_p).as_deref(),
                                    Some(head_after.as_bytes()),
                                    "n={n}"
                                );
                                assert_eq!(read_opt(&del_sum_p), None, "n={n}");
                                assert_eq!(
                                    read_opt(&new_sum_p).as_deref(),
                                    Some(new_sum_after.as_bytes()),
                                    "n={n}"
                                );
                                assert_eq!(
                                    read_opt(&arch_p).as_deref(),
                                    Some(arch_body.as_bytes()),
                                    "n={n}"
                                );
                            }
                            Some(RunState::Aborted | RunState::RolledBack) => {
                                assert_eq!(
                                    read_opt(&facts_p).as_deref(),
                                    Some(facts_before.as_bytes()),
                                    "n={n}"
                                );
                                assert_eq!(read_opt(&head_p), None, "n={n}");
                                assert_eq!(
                                    read_opt(&del_sum_p).as_deref(),
                                    Some(del_sum_before.as_bytes()),
                                    "n={n}"
                                );
                                assert_eq!(read_opt(&new_sum_p), None, "n={n}");
                                assert_eq!(read_opt(&arch_p), None, "n={n}");
                            }
                            other => panic!("n={n}: 想定外の回復結果 {other:?}"),
                        }
                    }
                }
            }
        }
        let _ = fs::remove_dir_all(&d);
        if reached_applied_cleanly {
            break;
        }
    }
    assert!(reached_applied_cleanly, "どこかの n で完走するはず");
}

/// B-8 (10b): commit_run には停止フラグの引数が無く、staged のあとで停止フラグが立っても
/// aborted にはならず applied で書き切る（または失敗時 rolled_back になる）
#[test]
fn b8_10b_staged_ignores_stop_flag_and_finishes_or_rolls_back() {
    let _guard = FailReset;
    let (d, vault, v) = setup_env("b8-10b");
    let head_t = vault_target(dream::HEAD_FILE);
    let head_p = vault.join(dream::HEAD_FILE);
    let body = dream::head_md("2026-11-21", "最後まで書き切る頭の中。");

    let now = 1_795_212_000;
    let off = 9 * 3600;
    let started = start_run(
        &v,
        Some(&vault),
        "dream",
        None,
        std::slice::from_ref(&head_t),
        now,
        off,
    )
    .unwrap();

    // staged 追記の直後（手順 6 の直前）で外部の停止フラグが立つ状況を模擬
    let stop = AtomicBool::new(false);
    let mut hook = |_t: &str, _p: &Path| {
        stop.store(true, Ordering::SeqCst);
    };
    let mut notes = Vec::new();
    let out = commit_run_inner(
        &v,
        Some(&vault),
        &started,
        CommitPlan {
            planned: vec![Planned {
                target: head_t.clone(),
                body: Some(body.clone()),
            }],
            archive_body: None,
            counts: BTreeMap::new(),
        },
        now + 1,
        off,
        &mut notes,
        Some(&mut hook),
    );
    assert!(stop.load(Ordering::SeqCst));
    assert_eq!(out, Outcome::Applied);
    assert_eq!(latest_run_state(&v, &started.run), Some(RunState::Applied));
    assert_eq!(fs::read_to_string(&head_p).unwrap(), body);

    // 失敗が起きた場合も aborted ではなく rolled_back になる
    let started2 = start_run(
        &v,
        Some(&vault),
        "dream",
        None,
        std::slice::from_ref(&head_t),
        now + 5,
        off,
    )
    .unwrap();
    let body2 = dream::head_md("2026-11-21", "途中で失敗する頭の中。");
    // body2 の object(1), staged(2), write_verified(3) → 3 回目で失敗
    Versions::fail_after(3);
    let mut hook2 = |_t: &str, _p: &Path| {
        stop.store(true, Ordering::SeqCst);
    };
    let out2 = commit_run_inner(
        &v,
        Some(&vault),
        &started2,
        CommitPlan {
            planned: vec![Planned {
                target: head_t,
                body: Some(body2),
            }],
            archive_body: None,
            counts: BTreeMap::new(),
        },
        now + 6,
        off,
        &mut notes,
        Some(&mut hook2),
    );
    Versions::fail_after(0);
    assert!(matches!(out2, Outcome::RolledBack(_)), "{out2:?}");
    assert_eq!(
        latest_run_state(&v, &started2.run),
        Some(RunState::RolledBack)
    );
    assert_eq!(fs::read_to_string(&head_p).unwrap(), body);

    let _ = fs::remove_dir_all(&d);
}
