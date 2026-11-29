//! 記憶の試験: 会話の印（reflect）・印象（impression）・調べものメモ（notes）

use super::*;

#[test]
fn reflect_prunes_old_days() {
    let d = tmp("reflect-prune");
    let s = Store::open(&d).unwrap();
    s.count_sig("2026-01-01", &[reflect::Sig::Replied]).unwrap();
    s.count_sig("2026-07-01", &[reflect::Sig::Replied]).unwrap();
    assert_eq!(s.sig_dates(), vec!["2026-07-01".to_string()], "120 日より前は新しい日に消す");
}

/// `--memory-impression`: 版オンでも印象.md が対象の候補に入り、読み直しと一緒に置き換わる（候補に無いと回ごと失敗する）
#[test]
fn impression_is_written_with_versions_on() {
    let d = tmp("impression-versions");
    let vault_dir = d.join("vault");
    Store::open(&d)
        .unwrap()
        .append_turn("2026-11-04", "紅茶が大好き", "いいね")
        .unwrap();
    let vault = dream::Vault::open(&vault_dir).unwrap().with_impression(true);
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
    let base = simple_dream_asker("紅茶が大好き");
    let ask: dream::Asker = Arc::new(move |p: &str, i: &str, n, s: &AtomicBool| {
        if p.ends_with(impression::TOPICS_PROMPT) {
            Ok("話題: 紅茶｜アールグレイが好きだって".into())
        } else {
            base(p, i, n, s)
        }
    });
    m.set_dream(ask, vault, &mut notes);
    let t0 = m.last_beat;
    wait_job_at(&mut m, t0, &mut notes);
    let v = versions::Versions::new(&d);
    let lines = versions::read_runs(&v.runs_path()).unwrap();
    assert!(matches!(lines.last(), Some(versions::RunLine::Applied { .. })));
    let md = fs::read_to_string(vault_dir.join(impression::IMPRESSION_FILE)).unwrap();
    assert!(md.contains("- 紅茶: アールグレイが好きだって（[[2026-11-04]]）"), "{md}");
    assert!(notes.iter().any(|n| n.contains("印象 雰囲気 0 行")), "{notes:?}");
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

// ---------- 印象 段階 2: system に入れる・話題の名前で日記を引く ----------

#[test]
fn impression_goes_into_the_head_without_dates_or_notes() {
    let (d, mut m, notes) = imp_mem("imp-head");
    let h = m.take_head().unwrap().unwrap();
    assert!(h.starts_with("相手は神戸に住んでいる。"), "頭の中が先: {h}");
    assert!(h.contains("最近の相手: 昼ごはんの話をよくする。"), "{h}");
    assert!(h.contains("よく話す話題: "), "{h}");
    assert!(!h.contains("2026-11"), "日付は入れない: {h}");
    assert!(!h.contains("昼に食べるみたい"), "目次の様子は入れない: {h}");
    assert!(!h.contains("サーバー移管"), "一度だけの話題は並べない: {h}");
    assert!(notes.iter().any(|n| n.contains("話題の名前で日記を引く（2 件）")), "{notes:?}");
    m.finish(&mut Vec::new());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_topic_name_pulls_its_diaries_and_rebases_day_words() {
    let (d, mut m, _) = imp_mem("imp-recall");
    let (b, why) = m.block_for("今日もチャーハン食べたよ").unwrap();
    assert_eq!(why, "話題の目次に当たった");
    assert!(b.contains("6日前の日記: 昼ごはんはチャーハンを食べる\n"), "まとめの文に名前が無ければ項目だけ: {b}");
    assert!(b.contains("11日前の日記: 天気とチャーハンの話をした。 昼ごはんはチャーハン\n"), "{b}");
    assert!(!b.contains("明日は終日出社"), "名前の入っていない項目は入れない: {b}");
    assert!(inner_chars(&b) <= MEMORY_CHARS, "{b}");
    let (b, _) = m.block_for("サーバー移管どうなったかな").unwrap();
    assert!(b.contains("個人のサーバー移管の進捗"), "一度だけの話題も引く: {b}");
    assert!(m.block_for("明日の天気は").is_none(), "どの日記にも出る名前は引かない");
    assert!(m.block_for("明日の予定は").is_none(), "その日から見た言葉の名前は引かない");
    m.finish(&mut Vec::new());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn owner_edits_to_the_impression_are_read_on_the_next_beat() {
    let (d, mut m, _) = imp_mem("imp-edit");
    let _ = m.take_head();
    let v = dream::Vault::open(&d.join("vault")).unwrap();
    v.write(
        impression::IMPRESSION_FILE,
        &IMP_MD.replace("昼ごはんの話をよくする", "夜ふかしが多い"),
    )
    .unwrap();
    let mut notes = Vec::new();
    let t = m.last_beat + BEAT_S;
    m.tick_at(t, false, false, &mut notes);
    let h = m.take_head().unwrap().unwrap();
    assert!(h.contains("夜ふかしが多い。"), "{h}");
    assert!(
        !notes.iter().any(|n| n.contains("覚え書きが書き換えられた")),
        "印象の書き換えでは見直しを始めない: {notes:?}"
    );
    m.finish(&mut Vec::new());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn without_impression_the_head_and_blocks_are_as_before() {
    let d = tmp("imp-off");
    let mut notes = Vec::new();
    let mut m = Memory::open(&d, None, 0, Some("2026-11-24".into()), false, &mut notes).unwrap();
    let v = imp_vault(&d.join("vault"));
    let v = dream::Vault::open(&v.root).unwrap();
    let ask: dream::Asker = Arc::new(|_p, _i, _n, _s| Ok(String::new()));
    m.set_dream(ask, v, &mut notes);
    assert_eq!(m.take_head().unwrap().as_deref(), Some("相手は神戸に住んでいる。"));
    assert!(m.block_for("今日もチャーハン食べたよ").is_none());
    m.finish(&mut Vec::new());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn research_notes_are_picked_up_on_the_beat_and_come_first() {
    let (d, mut m, _) = imp_mem("notes-mem");
    let dir = d.join("vault").join("調べもの");
    let mut notes = Vec::new();
    m.set_notes(&dir, &mut notes);
    assert!(notes.iter().any(|n| n.contains("今 0 件")), "{notes:?}");
    assert!(m.block_for("この前調べてもらったやつ何だっけ").is_none());
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("2026-11-23 チャーハンの作り方.md"),
        "# チャーハンの作り方\n\n- 頼んだ先: Claude\n- 頼んだこと: パラパラのチャーハンの作り方\n\n## 答え\n\nご飯を先に卵と混ぜる。\n",
    )
    .unwrap();
    let mut notes = Vec::new();
    let t = m.last_beat + BEAT_S;
    m.tick_at(t, false, false, &mut notes);
    assert!(notes.iter().any(|n| n == "記憶: 調べものメモ 1 件"), "{notes:?}");
    let (b, why) = m.block_for("クロードに調べてもらったチャーハンのやつ").unwrap();
    assert_eq!(why, "調べものメモに当たった", "話題の目次（チャーハン）より先");
    assert!(b.contains("昨日、Claudeに調べてもらった「チャーハンの作り方」の答え: ご飯を先に卵と混ぜる。"), "{b}");
    let (_, why) = m.block_for("今日もチャーハンだった").unwrap();
    assert_eq!(why, "話題の目次に当たった", "手がかりが無ければ今までどおり");
    m.finish(&mut Vec::new());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn temper_sulks_after_a_gap_and_comes_back_with_talk() {
    use std::sync::atomic::AtomicU8;
    let d = tmp("temper");
    let mut notes = Vec::new();
    let mut m = Memory::open(&d, None, 0, Some("2026-11-28".into()), false, &mut notes).unwrap();
    m.store.count_sig("2026-11-20", &[reflect::Sig::Replied]).unwrap();
    let h = Arc::new(AtomicU8::new(0));
    m.set_temper(h.clone(), &mut notes);
    assert_eq!(temper::load(&h), temper::Temper::Even, "印が無ければ持ち越さない");
    assert!(notes.iter().any(|n| n.contains("--memory-reflect があるときだけ")), "{notes:?}");

    m.set_reflect(true, &mut notes);
    let mut notes = Vec::new();
    m.set_temper(h.clone(), &mut notes);
    assert_eq!(temper::load(&h), temper::Temper::Sulky);
    assert!(notes.iter().any(|n| n == "記憶: 機嫌が「少しすねている」になった"), "{notes:?}");
    for i in 0..temper::SULK_LIFT_REPLIES {
        m.record_turn(&format!("話{i}"), "うん", &mut notes);
    }
    assert_eq!(temper::load(&h), temper::Temper::Even);
    assert!(notes.iter().any(|n| n == "記憶: 機嫌が「いつもどおり」になった"), "{notes:?}");
    let _ = fs::remove_dir_all(&d);
}
