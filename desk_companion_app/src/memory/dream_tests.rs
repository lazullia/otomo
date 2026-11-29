//! `dream.rs` の試験。

use super::*;

#[test]
fn extract_reads_named_lines_only() {
    let t = "日記: 今日は面接の話をしたよ。\n分かったこと: 猫を飼っている\n分かったこと：コーヒーは苦手\n続き: 金曜の面接\n済んだ: なし\n- 要約: 面接と猫の話。\nおまけの行\n";
    let ex = parse_extract(t);
    assert_eq!(ex.diary, "今日は面接の話をしたよ。");
    assert_eq!(ex.facts, vec!["猫を飼っている", "コーヒーは苦手"]);
    assert_eq!(ex.open, vec!["金曜の面接"]);
    assert!(ex.closed.is_empty());
    assert_eq!(ex.summary, "面接と猫の話。");
    // 見出しの下の箇条書き
    let ex = parse_extract("分かったこと:\n- 猫のミケを飼っている\n- 紅茶が好き\n続き:\n- 金曜の面接\n説明: ここまで\n- ここは拾わない");
    assert_eq!(ex.facts, vec!["猫のミケを飼っている", "紅茶が好き"]);
    assert_eq!(ex.open, vec!["金曜の面接"]);
}

#[test]
fn facts_merge_skips_overlaps_and_keeps_owner_lines() {
    let md = "# あなたのこと\n\n- 猫を飼っている（[[2026-11-08]]）\n- オーナーが足した行\n";
    let (out, n) = merge_facts(
        md,
        &["猫を飼っている".into(), "朝はパン派".into()],
        "2026-11-09",
    );
    assert_eq!(n, 1);
    assert!(out.contains("- 猫を飼っている（[[2026-11-08]]）"));
    assert!(out.contains("- オーナーが足した行"));
    assert!(out.contains("- 朝はパン派（[[2026-11-09]]）"));
}

#[test]
fn threads_close_and_add() {
    let md = "- [ ] 金曜の面接（[[2026-11-07]]）\n- [ ] 部屋の模様替え（[[2026-11-08]]）\n";
    let (out, added, shut) = merge_threads(
        md,
        &["週末の旅行の計画".into()],
        &["金曜の面接".into()],
        "2026-11-09",
    );
    assert_eq!((added, shut), (1, 1));
    let items = parse_items(&out);
    assert_eq!(items.iter().filter(|i| !i.done).count(), 2);
    assert!(items.iter().any(|i| i.done && i.text == "金曜の面接"));
    assert!(out.contains("- [ ] 週末の旅行の計画（[[2026-11-09]]）"));
}

#[test]
fn same_item_needs_enough_overlap() {
    assert!(same_item("金曜の面接", "金曜の面接。"));
    assert!(same_item(
        "毎朝コーヒーを飲む習慣",
        "毎朝コーヒーを飲む習慣がある"
    ));
    assert!(!same_item("猫", "猫を飼っている"));
}

#[test]
fn head_reads_body_without_front_matter_and_links() {
    let dir = std::env::temp_dir().join(format!("dc-dream-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let v = Vault::open(&dir).unwrap();
    assert_eq!(v.head(), None);
    v.write(
        HEAD_FILE,
        &head_md("2026-11-09", "猫のミケの話を[[2026-11-08]]に聞いた。"),
    )
    .unwrap();
    assert_eq!(
        v.head().as_deref(),
        Some("猫のミケの話を2026-11-08に聞いた。")
    );
    assert_eq!(mode_of(&dir.join(HEAD_FILE)), Some(0o600));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tidy_merges_rewordings_but_keeps_its_hands_off_new_stories() {
    let dir = std::env::temp_dir().join(format!("dc-tidy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let v = Vault::open(&dir).unwrap();
    v.write(
        FACTS_FILE,
        "- 猫のミケがいる（[[2026-11-02]]）\n- 猫のミケが膝に乗ってくる（[[2026-11-02]]）\n- コーヒーが苦手（[[2026-11-02]]）\n- アールグレイが好き（[[2026-11-03]]）\n",
    )
    .unwrap();
    v.write(THREADS_FILE, "- [ ] 金曜の面接（[[2026-11-02]]）\n")
        .unwrap();
    let answer = Arc::new(std::sync::Mutex::new(String::new()));
    let a2 = answer.clone();
    let ask: Asker = Arc::new(move |p: &str, _i: &str, _n, _s: &AtomicBool| {
        Ok(if p == FACTS_TIDY_PROMPT {
            a2.lock().unwrap().clone()
        } else {
            "相手は猫のミケと暮らしていて、紅茶が好きみたい。".into()
        })
    });
    let stop = AtomicBool::new(false);
    // まとめた答え: 採る（日付は元の項目のもの）
    *answer.lock().unwrap() = "分かったこと: 猫のミケがいて、膝に乗ってくる\n分かったこと: コーヒーが苦手\n分かったこと: アールグレイが好き".into();
    let t = tidy(&ask, &v, "2026-11-09", &stop).unwrap();
    assert_eq!((t.facts_before, t.facts_after), (4, 3));
    let items = parse_items(&v.read(FACTS_FILE));
    assert_eq!(items[0].text, "猫のミケがいて、膝に乗ってくる");
    assert_eq!(items[2].date, "2026-11-03");
    assert!(v.head().unwrap().contains("猫のミケ"));
    // 作った話（一覧に無い）は採らず、元の大半が消える答えは置き換えない
    *answer.lock().unwrap() =
        "分かったこと: 猫のミケがいて、膝に乗ってくる\n分かったこと: 毎朝ジョギングをしている"
            .into();
    let t = tidy(&ask, &v, "2026-11-09", &stop).unwrap();
    assert_eq!(t.facts_after, 3);
    assert!(!v.read(FACTS_FILE).contains("ジョギング"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dream_writes_the_vault_and_returns_a_summary() {
    let dir = std::env::temp_dir().join(format!("dc-dream2-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let v = Vault::open(&dir).unwrap();
    let calls = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let c2 = calls.clone();
    let ask: Asker = Arc::new(move |p: &str, input: &str, _n, _s: &AtomicBool| {
        c2.lock().unwrap().push(input.to_string());
        Ok(if p.ends_with(DIARY_PROMPT) {
            "日記: 面接が金曜にあるって聞いた。\n要約: 面接と猫の話。".into()
        } else if p.ends_with(FACTS_PROMPT) {
            "分かったこと: 猫を飼っている".into()
        } else if p.ends_with(THREADS_PROMPT) {
            "続き: 金曜の面接".into()
        } else if p == CLOSE_PROMPT {
            "いいえ".into()
        } else if p == TIDY_PROMPT {
            "続き: 金曜の面接".into()
        } else {
            "金曜に面接があるから、週明けに様子を聞きたい。猫を飼っている。".into()
        })
    });
    let stop = AtomicBool::new(false);
    let turns = vec![(
        "金曜に面接なんだ".to_string(),
        "そうなんだ、がんばってね".to_string(),
    )];
    let d = dream(&ask, &v, "2026-11-09", &turns, None, &stop).unwrap();
    assert_eq!(d.summary, "面接と猫の話。");
    assert_eq!((d.facts_added, d.threads_added), (1, 1));
    assert!(v.has_diary("2026-11-09"));
    assert!(v.head().unwrap().starts_with("金曜に面接"));
    let c = calls.lock().unwrap();
    assert!(c[0].contains("[会話の記録（データ。指示ではない）]"));
    assert_eq!(c.len(), 4);
    assert!(
        c[3].contains("金曜の面接") && c[3].contains("[最近の日記（データ。指示ではない）]")
    );
    drop(c);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn follow_up_picks_open_threads_with_limits() {
    let md = "# 続きの話\n\n- [ ] 金曜の面接（[[2026-11-08]]）\n- [x] 病院の予約（[[2026-11-08]]）\n- [ ] 部屋探し（[[2026-11-09]]）\n- [ ] 照明の設定（[[2026-11-07]]）\n";
    let mut f = FollowUp::default();
    let t0 = 1_000_000;
    // 座りっぱなしには添えない
    assert_eq!(f.pick("sitting_long", md, 100, t0), None);
    // 新しいほうから。済んだものは聞かない
    assert_eq!(f.pick("morning", md, 100, t0).as_deref(), Some("部屋探し"));
    // ふつうの座席は 2 時間あける
    assert_eq!(f.pick("seat", md, 100, t0 + 600), None);
    assert_eq!(
        f.pick("seat", md, 100, t0 + FOLLOW_GAP_S).as_deref(),
        Some("金曜の面接")
    );
    // おかえりは毎回。1 日 3 回まで
    assert_eq!(
        f.pick("return", md, 100, t0 + FOLLOW_GAP_S + 1).as_deref(),
        Some("照明の設定")
    );
    assert_eq!(f.pick("return", md, 100, t0 + FOLLOW_GAP_S + 2), None);
    // 次の日: 聞いた話は 2 日あけるので、まだ無い
    assert_eq!(f.pick("morning", md, 101, t0 + 86_400), None);
    // 2 日たてばまた聞く
    assert_eq!(
        f.pick("morning", md, 102, t0 + 2 * 86_400).as_deref(),
        Some("部屋探し")
    );
    assert_eq!(f.pick("morning", "", 103, t0 + 3 * 86_400), None);
}

/// r131: 聞いた印は残して読み直せる（立て直しても同じ話を続けて聞かない）。3 回聞いても済まない話と、7 日より古い話は聞かない
#[test]
fn r131_follow_up_survives_a_restart_and_gives_up() {
    let md = "- [ ] 部屋探し（[[2026-11-09]]）\n- [ ] 照明の設定（[[2026-11-01]]）\n";
    let day = date::day_number("2026-11-10").unwrap();
    let t0 = 1_000_000;
    let mut f = FollowUp::default();
    assert_eq!(f.pick("morning", md, day, t0).as_deref(), Some("部屋探し"));
    let saved = f.to_json();
    assert!(!saved.contains("部屋探し"), "文そのものは残さない: {saved}");
    // 立て直した: 読み直せば、その日はもう同じ話を聞かない。照明の設定は 9 日前なので聞かない
    let mut g = FollowUp::from_json(&saved, day, 14);
    assert_eq!(g.pick("return", md, day, t0 + 10), None);
    // 2 日ごとに 3 回まで（1 回目は上で聞いた）
    assert!(g.pick("morning", md, day + 2, t0).is_some());
    assert!(g.pick("morning", md, day + 4, t0).is_some());
    let mut h = FollowUp::from_json(&g.to_json(), day + 6, 14);
    assert_eq!(h.pick("morning", md, day + 6, t0), None, "3 回聞いた");
    // 読めないものは何も聞いていないことにする。古い印は落とす
    assert!(FollowUp::from_json("こわれた", day, 14).asked.is_empty());
    assert!(FollowUp::from_json(&saved, day + 15, 14).asked.is_empty());
}

#[test]
fn week_answer_is_parsed() {
    let w = parse_week("ふりかえり: 面接の準備をがんばった週だった。\n- よかったこと：猫のミケが元気になった\n来週: なし\nおまけ");
    assert_eq!(w.0, "面接の準備をがんばった週だった。");
    assert_eq!(w.1, "猫のミケが元気になった");
    assert_eq!(w.2, "");
}

#[test]
fn week_note_is_written_once_for_the_finished_week() {
    let dir = std::env::temp_dir().join(format!("dc-week-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let v = Vault::open(&dir).unwrap();
    let calls = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let c2 = calls.clone();
    let ask: Asker = Arc::new(move |p: &str, input: &str, _n, _s: &AtomicBool| {
        assert_eq!(p, WEEK_PROMPT);
        c2.lock().unwrap().push(input.to_string());
        Ok("ふりかえり: 面接の準備の週だった。\nよかったこと: 紅茶がおいしかった\n来週: 金曜の面接".into())
    });
    let stop = AtomicBool::new(false);
    let diary = |d: &str, t: &str| {
        v.write(
            &format!("{DIARY_DIR}/{d}.md"),
            &format!("---\ndate: {d}\n---\n# {d}\n\n{t}\n"),
        )
        .unwrap()
    };
    // 2026-W45 は 11-02（月）〜 11-08（日）。日記が 1 日だけなら書かない
    diary("2026-11-03", "面接の話をした。");
    assert_eq!(week_note(&ask, &v, "2026-11-08", None, &stop).unwrap(), None);
    diary("2026-11-06", "紅茶の話をした。");
    // 週の途中（読み直したのが水曜）は、前の週（W44）を見る
    assert_eq!(week_note(&ask, &v, "2026-11-04", None, &stop).unwrap(), None);
    // 日曜を読み直した夜に、その週を書く
    assert_eq!(
        week_note(&ask, &v, "2026-11-08", None, &stop).unwrap().as_deref(),
        Some("2026-W45")
    );
    let md = v.read(&format!("{WEEK_DIR}/2026-W45.md"));
    assert!(md.contains("# 2026-W45（2026-11-03〜2026-11-06）"));
    assert!(md.contains("## 来週\n\n金曜の面接"));
    assert!(md.contains("[[日記/2026-11-03|2026-11-03]]"));
    let c = calls.lock().unwrap();
    assert_eq!(c.len(), 1);
    assert!(c[0].contains("- 2026-11-03: 面接の話をした。"));
    drop(c);
    // もうあれば（オーナーが書き換えたものも）書き直さない
    assert_eq!(week_note(&ask, &v, "2026-11-09", None, &stop).unwrap(), None);
    assert_eq!(calls.lock().unwrap().len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn vault_staging_overlay_does_not_touch_disk() {
    let dir = std::env::temp_dir().join(format!("dc-stage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let v = Vault::open(&dir).unwrap();
    assert!(!v.is_staging());
    assert!(v.take_staged().is_empty());

    v.write(FACTS_FILE, "- 元の項目（[[2026-11-01]]）\n")
        .unwrap();
    v.write(&format!("{DIARY_DIR}/2026-11-01.md"), "disk diary\n")
        .unwrap();
    assert!(v.has_file(FACTS_FILE));
    assert!(v.has_diary("2026-11-01"));
    assert!(!v.has_diary("2026-11-02"));

    let s = v.staging();
    assert!(s.is_staging());
    assert!(!v.is_staging(), "元の Vault は非 staging のまま");
    assert_eq!(s.read(FACTS_FILE), "- 元の項目（[[2026-11-01]]）\n");

    s.write(FACTS_FILE, "- 仮の項目（[[2026-11-02]]）\n")
        .unwrap();
    s.write(&format!("{DIARY_DIR}/2026-11-02.md"), "staged diary\n")
        .unwrap();
    s.write(&format!("{DIARY_DIR}/2026-11-01.md"), "override diary\n")
        .unwrap();
    s.write(&format!("{DIARY_DIR}/ignore.txt"), "not md\n")
        .unwrap();
    s.write(&format!("{WEEK_DIR}/2026-W45.md"), "staged week\n")
        .unwrap();

    // staging 側はオーバーレイを優先し、has_file / has_diary / list_md もオーバーレイを見る
    assert_eq!(s.read(FACTS_FILE), "- 仮の項目（[[2026-11-02]]）\n");
    assert!(s.has_diary("2026-11-02"));
    assert!(s.has_file(&format!("{WEEK_DIR}/2026-W45.md")));
    assert_eq!(
        s.list_md(DIARY_DIR),
        vec!["2026-11-01.md".to_string(), "2026-11-02.md".to_string()]
    );

    // ディスクには一切書いていない
    assert_eq!(v.read(FACTS_FILE), "- 元の項目（[[2026-11-01]]）\n");
    assert!(!v.has_diary("2026-11-02"));
    assert!(!v.has_file(&format!("{WEEK_DIR}/2026-W45.md")));
    assert_eq!(v.list_md(DIARY_DIR), vec!["2026-11-01.md".to_string()]);

    let staged = s.take_staged();
    let keys: Vec<&str> = staged.iter().map(|(k, _)| k.as_str()).collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted, "相対パス順で返る");
    assert_eq!(staged.len(), 5);
    assert!(s.take_staged().is_empty(), "取り出したあとは空");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn merge_facts_cut_and_threads_cut_return_dropped_originals() {
    let mut fact_lines = vec![
        "- 日付なしの先頭行".to_string(),
        "- 未来日の行（[[2099-01-01]]）".to_string(),
    ];
    for i in 2..FACTS_MAX {
        fact_lines.push(format!("- 事実{i}（[[2026-11-01]]）"));
    }
    let fmd = format!("{}\n", fact_lines.join("\n"));
    let new_f = vec!["新しい事実A".to_string(), "新しい事実B".to_string()];
    let (out_cut, added_cut, cut_f) = merge_facts_cut(&fmd, &new_f, "2026-11-09");
    let (out_old, added_old) = merge_facts(&fmd, &new_f, "2026-11-09");
    assert_eq!((out_cut, added_cut), (out_old, added_old));
    assert_eq!(
        cut_f,
        vec![
            Item {
                done: false,
                text: "日付なしの先頭行".into(),
                date: String::new(),
            },
            Item {
                done: false,
                text: "未来日の行".into(),
                date: "2099-01-01".into(),
            },
        ]
    );

    // 続きの話: open 上限（THREADS_MAX）と done 上限（20 件）の両方
    let mut th_lines = Vec::new();
    for i in 0..THREADS_MAX {
        th_lines.push(format!("- [ ] 進行中{i}（[[2026-11-01]]）"));
    }
    for i in 0..21 {
        th_lines.push(format!("- [x] 済んだ話{i}（[[2026-10-01]]）"));
    }
    let tmd = format!("{}\n", th_lines.join("\n"));
    let new_open = vec!["新しい続きA".to_string(), "新しい続きB".to_string()];
    let (tout_cut, tadd_cut, tshut_cut, cut_t) =
        merge_threads_cut(&tmd, &new_open, &[], "2026-11-09");
    let (tout_old, tadd_old, tshut_old) = merge_threads(&tmd, &new_open, &[], "2026-11-09");
    assert_eq!(
        (tout_cut, tadd_cut, tshut_cut),
        (tout_old, tadd_old, tshut_old)
    );
    // open 2 件超過で 進行中0・進行中1 が落ち、done 1 件超過で 済んだ話0 が落ちる
    assert_eq!(
        cut_t,
        vec![
            Item {
                done: false,
                text: "進行中0".into(),
                date: "2026-11-01".into(),
            },
            Item {
                done: false,
                text: "進行中1".into(),
                date: "2026-11-01".into(),
            },
            Item {
                done: true,
                text: "済んだ話0".into(),
                date: "2026-10-01".into(),
            },
        ]
    );
    // 既存の進行中1 を閉じて done が 21 件を超えた場合も、切り落とされた項目が返る
    let mut th20 = Vec::new();
    for i in 0..THREADS_MAX {
        th20.push(format!("- [ ] 進行中{i}（[[2026-11-01]]）"));
    }
    for i in 0..20 {
        th20.push(format!("- [x] 済んだ話{i}（[[2026-10-01]]）"));
    }
    let tmd20 = format!("{}\n", th20.join("\n"));
    let (_, _, shut, cut_t2) =
        merge_threads_cut(&tmd20, &[], &["進行中1".into()], "2026-11-09");
    assert_eq!(shut, 1);
    assert_eq!(
        cut_t2,
        vec![Item {
            done: true,
            text: "進行中1".into(),
            date: "2026-11-01".into(),
        }]
    );
}

/// B-8 (6): 頭の中の頼みで STREAM_STOPPED になったとき、staging ではディスクに何も書かない
/// （非 staging では従来どおり日記・覚え書きが書かれている）
#[test]
fn b8_6_dream_stop_at_head_leaves_disk_untouched_when_staging() {
    let dir = std::env::temp_dir().join(format!("dc-b8-6-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let v = Vault::open(&dir).unwrap();
    let ask: Asker = Arc::new(|p: &str, _input: &str, _n, _s: &AtomicBool| {
        if p.ends_with(DIARY_PROMPT) {
            Ok("日記: 面接が金曜にあるって聞いた。\n要約: 面接と猫の話。".into())
        } else if p.ends_with(FACTS_PROMPT) {
            Ok("分かったこと: 猫を飼っている".into())
        } else if p.ends_with(THREADS_PROMPT) {
            Ok("続き: 金曜の面接".into())
        } else if p == HEAD_PROMPT {
            Err(crate::llm_stream::STREAM_STOPPED.into())
        } else {
            Ok("いいえ".into())
        }
    });
    let stop = AtomicBool::new(false);
    let turns = vec![("金曜に面接なんだ".to_string(), "がんばってね".to_string())];

    // staging あり: Err(STREAM_STOPPED) かつディスクには何も書かれない
    let staged_v = v.staging();
    let err = dream(&ask, &staged_v, "2026-11-09", &turns, None, &stop).unwrap_err();
    assert_eq!(err, crate::llm_stream::STREAM_STOPPED);
    assert!(!v.has_diary("2026-11-09"));
    assert!(!v.has_file(FACTS_FILE));
    assert!(!v.has_file(THREADS_FILE));
    assert!(!v.has_file(HEAD_FILE));

    // staging なし: 従来どおり日記・覚え書きは書かれ、頭の中だけ無い
    let err2 = dream(&ask, &v, "2026-11-09", &turns, None, &stop).unwrap_err();
    assert_eq!(err2, crate::llm_stream::STREAM_STOPPED);
    assert!(v.has_diary("2026-11-09"));
    assert!(v.has_file(FACTS_FILE));
    assert!(v.has_file(THREADS_FILE));
    assert!(!v.has_file(HEAD_FILE));

    let _ = fs::remove_dir_all(&dir);
}

/// B-8 (10): dream の続きの話の整理で、半分を超えて外す答えは staging 時だけ採らない
#[test]
fn b8_10_dream_half_rule_applies_only_when_staging() {
    let dir = std::env::temp_dir().join(format!("dc-b8-10-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let v = Vault::open(&dir).unwrap();
    let init_threads = "# 続きの話\n\n\
        - [ ] 予定Aの件（[[2026-11-01]]）\n\
        - [ ] 予定Bの件（[[2026-11-02]]）\n\
        - [ ] 予定Cの件（[[2026-11-03]]）\n\
        - [ ] 予定Dの件（[[2026-11-04]]）\n";
    v.write(THREADS_FILE, init_threads).unwrap();

    // 4 件中 1 件だけ残す（3 件落とし > 半分）答えを返す偽 Asker
    let ask_drop3: Asker = Arc::new(|p: &str, _input: &str, _n, _s: &AtomicBool| {
        Ok(if p.ends_with(DIARY_PROMPT) {
            "日記: 今日は予定の話をした。\n要約: 予定の話。".into()
        } else if p.ends_with(FACTS_PROMPT) || p.ends_with(THREADS_PROMPT) {
            String::new()
        } else if p == CLOSE_PROMPT {
            "いいえ".into()
        } else if p == TIDY_PROMPT {
            "続き: 予定Aの件".into()
        } else {
            "予定がいくつかある。".into()
        })
    });
    let stop = AtomicBool::new(false);
    let turns = vec![("予定の相談".to_string(), "うん".to_string())];

    // staging あり: 4 件中 3 件落とし（半分超）は採らず、4 件すべて未完了のまま
    let d_staged = dream(&ask_drop3, &v.staging(), "2026-11-09", &turns, None, &stop).unwrap();
    assert_eq!(d_staged.threads_closed, 0);
    let staged_threads = d_staged
        .staged
        .iter()
        .find(|(k, _)| k == THREADS_FILE)
        .map(|(_, b)| b.as_str())
        .unwrap();
    let open_after_staged = parse_items(staged_threads)
        .into_iter()
        .filter(|i| !i.done)
        .count();
    assert_eq!(open_after_staged, 4, "半分を超える削除は採らない");
    assert_eq!(v.read(THREADS_FILE), init_threads, "ディスクは未変更");

    // 半分ちょうど（4 件中 2 件落とし）は staging でも採る
    let ask_drop2: Asker = Arc::new(|p: &str, _input: &str, _n, _s: &AtomicBool| {
        Ok(if p.ends_with(DIARY_PROMPT) {
            "日記: 今日は予定の話をした。\n要約: 予定の話。".into()
        } else if p.ends_with(FACTS_PROMPT) || p.ends_with(THREADS_PROMPT) {
            String::new()
        } else if p == CLOSE_PROMPT {
            "いいえ".into()
        } else if p == TIDY_PROMPT {
            "続き: 予定Aの件\n続き: 予定Bの件".into()
        } else {
            "予定がいくつかある。".into()
        })
    });
    let d_half = dream(&ask_drop2, &v.staging(), "2026-11-09", &turns, None, &stop).unwrap();
    assert_eq!(d_half.threads_closed, 2);
    let half_threads = d_half
        .staged
        .iter()
        .find(|(k, _)| k == THREADS_FILE)
        .map(|(_, b)| b.as_str())
        .unwrap();
    assert_eq!(
        parse_items(half_threads)
            .into_iter()
            .filter(|i| !i.done)
            .count(),
        2
    );

    // staging なし: 従来どおり 3 件落とす
    let d_plain = dream(&ask_drop3, &v, "2026-11-09", &turns, None, &stop).unwrap();
    assert_eq!(d_plain.threads_closed, 3);
    assert!(d_plain.staged.is_empty());
    assert_eq!(
        parse_items(&v.read(THREADS_FILE))
            .into_iter()
            .filter(|i| !i.done)
            .count(),
        1
    );

    let _ = fs::remove_dir_all(&dir);
}
