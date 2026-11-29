//! 記憶の試験: 整理を避ける時間帯・作業印・空きメモリ（`--memory-guard`）

use super::*;

#[test]
fn guard_window_margin_and_stop_running_job() {
    use std::sync::atomic::AtomicI64;
    let off = 9 * 3600;
    let d = tmp("guard-11");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋に行ったよ", "いいね")
        .unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let clock = Arc::new(AtomicI64::new(unix_hm("2026-11-05", 3, 0, off)));
    let tight = Arc::new(AtomicBool::new(false));
    let g = guard_with(
        vec![crate::ext::QuietSpan::parse("02:00-05:00").unwrap()],
        Some(20),
        None,
        None,
        off,
        clock.clone(),
        tight,
    );
    let mut notes = Vec::new();
    let mut m = Memory::open(
        &d,
        Some(stoppable(calls.clone())),
        off,
        Some("2026-11-05".into()),
        false,
        &mut notes,
    )
    .unwrap();
    m.set_guard(g, &mut notes);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("記憶（--memory-guard）") && n.contains("02:00-05:00")),
        "{notes:?}"
    );
    // 避ける時間帯の中（03:00）では始まらない。同じ状態は 1 行だけ
    let before = notes.len();
    m.tick(true, &mut notes);
    m.tick(true, &mut notes);
    assert!(m.job.is_none() && m.job_due && calls.load(Ordering::SeqCst) == 0);
    assert_eq!(
        notes.len(),
        before + 1,
        "同じ控え理由は毎ティック出さない: {notes:?}"
    );

    // 開始前の余裕の中（01:45、02:00 の 15 分前 < 20 分）でも始まらない
    clock.store(unix_hm("2026-11-05", 1, 45, off), Ordering::SeqCst);
    m.tick(true, &mut notes);
    assert!(m.job.is_none() && m.job_due && calls.load(Ordering::SeqCst) == 0);

    // 避ける時間帯と余裕の外（01:30）なら始まる
    clock.store(unix_hm("2026-11-05", 1, 30, off), Ordering::SeqCst);
    m.tick(true, &mut notes);
    assert!(m.job.is_some(), "窓と余裕の外なら始まる");

    // 走っている途中に窓の中（02:05）へ入ると止める
    clock.store(unix_hm("2026-11-05", 2, 5, off), Ordering::SeqCst);
    for _ in 0..200 {
        m.tick(true, &mut notes);
        if m.job.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(m.job.is_none());
    assert!(m.stop.load(Ordering::SeqCst));
    assert!(m.job_due, "止めても失敗に数えず次へ回す");
    assert!(m.attempts.is_empty());
    assert!(d.join("stm/2026-11-04.jsonl").exists(), "会話は残す");
    assert!(
        notes.iter().any(|n| n.contains("途中でやめた")),
        "{notes:?}"
    );
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn guard_resume_waits_until_window_ends() {
    use std::sync::atomic::AtomicI64;
    let off = 9 * 3600;
    let d = tmp("guard-12");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋に行ったよ", "いいね")
        .unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let clock = Arc::new(AtomicI64::new(unix_hm("2026-11-05", 1, 30, off)));
    let tight = Arc::new(AtomicBool::new(false));
    let g = guard_with(
        vec![crate::ext::QuietSpan::parse("02:00-05:00").unwrap()],
        Some(20),
        None,
        None,
        off,
        clock.clone(),
        tight,
    );
    let mut notes = Vec::new();
    let mut m = Memory::open(
        &d,
        Some(stoppable(calls.clone())),
        off,
        Some("2026-11-05".into()),
        false,
        &mut notes,
    )
    .unwrap();
    m.set_guard(g, &mut notes);
    m.tick(true, &mut notes);
    assert!(m.job.is_some());

    clock.store(unix_hm("2026-11-05", 2, 10, off), Ordering::SeqCst);
    for _ in 0..200 {
        m.tick(true, &mut notes);
        if m.job.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(m.job.is_none() && m.job_due);

    // resume_at を 0 にしても、窓の内側（02:10）では再開しない
    m.resume_at = 0;
    m.tick(true, &mut notes);
    assert!(m.job.is_none() && calls.load(Ordering::SeqCst) == 1);

    // 窓の外（05:00）に出たら再開して終わる
    clock.store(unix_hm("2026-11-05", 5, 0, off), Ordering::SeqCst);
    wait_job(&mut m, &mut notes);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(!d.join("stm/2026-11-04.jsonl").exists());
    assert!(m
        .block_for("やあ")
        .unwrap()
        .0
        .contains("本屋に行ったって。"));
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn guard_busy_file_fresh_stale_and_missing() {
    use std::sync::atomic::AtomicI64;
    let d = tmp("guard-13");
    let busy_dir = tmp("guard-13-busy");
    fs::create_dir_all(&busy_dir).unwrap();
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋", "うん").unwrap();
    let busy = busy_dir.join("model.busy");
    let t0 = unix_hm("2026-11-05", 12, 0, 0);
    // 新鮮（1 分前 < 5 分）→ 開始を控える
    fs::write(&busy, format!("{}\n", t0 - 60)).unwrap();
    let clock = Arc::new(AtomicI64::new(t0));
    let tight = Arc::new(AtomicBool::new(false));
    let g = guard_with(
        Vec::new(),
        None,
        Some(busy.clone()),
        Some(5),
        0,
        clock,
        tight,
    );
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
    m.set_guard(g, &mut notes);
    m.tick(true, &mut notes);
    assert!(m.job.is_none() && m.job_due, "新鮮な印ファイルで止める");

    // 期限切れ（5 分前）→ 開始を許す
    fs::write(&busy, format!("{}\n", t0 - 300)).unwrap();
    wait_job(&mut m, &mut notes);
    assert!(!d.join("stm/2026-11-04.jsonl").exists());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
    let _ = fs::remove_dir_all(&busy_dir);

    // ファイル無し → 開始を許す
    let d2 = tmp("guard-13-miss");
    let s2 = Store::open(&d2).unwrap();
    s2.append_turn("2026-11-04", "本屋", "うん").unwrap();
    let g2 = guard_with(
        Vec::new(),
        None,
        Some(d2.join("no-such.busy")),
        Some(5),
        0,
        Arc::new(AtomicI64::new(t0)),
        Arc::new(AtomicBool::new(false)),
    );
    let mut notes2 = Vec::new();
    let mut m2 = Memory::open(
        &d2,
        Some(fake(true)),
        0,
        Some("2026-11-05".into()),
        false,
        &mut notes2,
    )
    .unwrap();
    m2.set_guard(g2, &mut notes2);
    wait_job(&mut m2, &mut notes2);
    assert!(!d2.join("stm/2026-11-04.jsonl").exists());
    m2.finish(&mut notes2);
    let _ = fs::remove_dir_all(&d2);
}

#[test]
fn guard_low_memory_blocks_then_allows() {
    use std::sync::atomic::AtomicI64;
    let d = tmp("guard-14");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋", "うん").unwrap();
    let t0 = unix_hm("2026-11-05", 12, 0, 0);
    let clock = Arc::new(AtomicI64::new(t0));
    let tight = Arc::new(AtomicBool::new(true));
    let g = guard_with(
        Vec::new(),
        None,
        None,
        None,
        0,
        clock.clone(),
        tight.clone(),
    );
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
    m.set_guard(g, &mut notes);
    m.tick(true, &mut notes);
    assert!(m.job.is_none() && m.job_due, "空きメモリ不足で止める");

    tight.store(false, Ordering::SeqCst);
    clock.store(t0 + BEAT_S, Ordering::SeqCst);
    wait_job(&mut m, &mut notes);
    assert!(!d.join("stm/2026-11-04.jsonl").exists());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn guard_clock_jump_stops_running_job_on_first_tick() {
    use std::sync::atomic::AtomicI64;
    let off = 9 * 3600;
    let d = tmp("guard-15");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋", "うん").unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let clock = Arc::new(AtomicI64::new(unix_hm("2026-11-05", 23, 0, off)));
    let tight = Arc::new(AtomicBool::new(false));
    let g = guard_with(
        vec![crate::ext::QuietSpan::parse("01:00-06:00").unwrap()],
        Some(30),
        None,
        None,
        off,
        clock.clone(),
        tight,
    );
    let mut notes = Vec::new();
    let mut m = Memory::open(
        &d,
        Some(stoppable(calls)),
        off,
        Some("2026-11-05".into()),
        false,
        &mut notes,
    )
    .unwrap();
    m.set_guard(g, &mut notes);
    m.tick(true, &mut notes);
    assert!(m.job.is_some());
    assert!(!m.stop.load(Ordering::SeqCst));

    // スリープ復帰のように 23:00 → 02:00 へ飛ぶ: 最初の 1 回の tick で stop が立つ
    clock.store(unix_hm("2026-11-06", 2, 0, off), Ordering::SeqCst);
    m.tick(true, &mut notes);
    assert!(
        m.stop.load(Ordering::SeqCst),
        "時計が窓へ飛んだ最初の tick で止める"
    );

    for _ in 0..200 {
        m.tick(true, &mut notes);
        if m.job.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(m.job.is_none() && m.job_due && m.attempts.is_empty());
    assert!(d.join("stm/2026-11-04.jsonl").exists());
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn without_guard_behavior_is_unchanged() {
    let d = tmp("no-guard");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋", "うん").unwrap();
    // 既定の guard なし: どの時差・時刻でも 01:00-06:00 に邪魔されず要約が始まる
    let now = unix_now();
    // 今の実時計が 03:00 に当たる時差を選ぶ
    let target_off = (3 * 3600 - now.rem_euclid(86_400)).rem_euclid(86_400);
    let mut notes = Vec::new();
    let mut m = Memory::open(
        &d,
        Some(fake(true)),
        target_off,
        Some("2026-11-05".into()),
        false,
        &mut notes,
    )
    .unwrap();
    assert!(m.guard.is_none());
    m.tick(true, &mut notes);
    assert!(m.job.is_some(), "ガード無しならそのまま始まる");
    wait_job(&mut m, &mut notes);
    assert!(!d.join("stm/2026-11-04.jsonl").exists());
    assert!(
        notes.iter().all(|n| !n.contains("memory-guard")),
        "ガード無しのときはガードの記録を出さない: {notes:?}"
    );
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn guard_keeps_untried_old_stm_and_expires_after_failure() {
    use std::sync::atomic::AtomicI64;
    let off = 9 * 3600;
    let d = tmp("guard-expire");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "ひみつ", "うん").unwrap();
    let clock = Arc::new(AtomicI64::new(unix_hm("2026-11-07", 3, 0, off)));
    let tight = Arc::new(AtomicBool::new(false));
    let g = guard_with(
        vec![crate::ext::QuietSpan::parse("02:00-05:00").unwrap()],
        Some(20),
        None,
        None,
        off,
        clock.clone(),
        tight,
    );
    let mut notes = Vec::new();
    // 3 日前（STM_KEEP_DAYS 超え）の会話がある状態でガード付きで開く
    let mut m = Memory::open_with_guard(
        &d,
        Some(fake(false)),
        off,
        Some("2026-11-07".into()),
        false,
        Some(g),
        &mut notes,
    )
    .unwrap();
    assert!(
        d.join("stm/2026-11-04.jsonl").exists(),
        "ガードありで未試行の会話は open の expire で消えない"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains("記憶（--memory-guard）") && n.contains("02:00-05:00")),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains("まだ要約を試していないので残す")),
        "{notes:?}"
    );

    // 避ける時間帯の中で tick しても要約は試されず、日が進んで expire が走っても消えない
    m.tick(true, &mut notes);
    assert!(m.job.is_none() && m.failed_days.is_empty());
    m.today = "2026-11-08".into();
    m.expire(&mut notes);
    assert!(
        d.join("stm/2026-11-04.jsonl").exists(),
        "日替わりで expire が走っても、要約を試していなければ残す"
    );

    // 避ける時間帯の外へ進めて要約を実際に試し、失敗させる
    clock.store(unix_hm("2026-11-08", 12, 0, off), Ordering::SeqCst);
    wait_job(&mut m, &mut notes);
    assert!(m.failed_days.contains("2026-11-04"));
    assert!(
        d.join("stm/2026-11-04.jsonl").exists(),
        "失敗した直後はまだ残す"
    );

    // 実際に失敗したあとに expire が走ると消える
    m.today = "2026-11-09".into();
    m.expire(&mut notes);
    assert!(
        !d.join("stm/2026-11-04.jsonl").exists(),
        "要約を頼んで失敗したあとは expire で消える"
    );
    assert!(notes.iter().any(|n| n.contains("消した")), "{notes:?}");
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn guard_stopped_summary_does_not_mark_failed_or_expire() {
    use std::sync::atomic::AtomicI64;
    let off = 9 * 3600;
    let d = tmp("guard-stop-no-fail");
    let s = Store::open(&d).unwrap();
    s.append_turn("2026-11-04", "本屋に行ったよ", "いいね")
        .unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let clock = Arc::new(AtomicI64::new(unix_hm("2026-11-07", 1, 30, off)));
    let tight = Arc::new(AtomicBool::new(false));
    let g = guard_with(
        vec![crate::ext::QuietSpan::parse("02:00-05:00").unwrap()],
        Some(20),
        None,
        None,
        off,
        clock.clone(),
        tight,
    );
    let mut notes = Vec::new();
    let mut m = Memory::open_with_guard(
        &d,
        Some(stoppable(calls)),
        off,
        Some("2026-11-07".into()),
        false,
        Some(g),
        &mut notes,
    )
    .unwrap();
    assert!(d.join("stm/2026-11-04.jsonl").exists());

    // 窓の外で要約を始め、途中で窓に入って STREAM_STOPPED で止めさせる
    m.tick(true, &mut notes);
    assert!(m.job.is_some());
    clock.store(unix_hm("2026-11-07", 2, 5, off), Ordering::SeqCst);
    for _ in 0..200 {
        m.tick(true, &mut notes);
        if m.job.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(m.job.is_none() && m.job_due);
    assert!(
        m.failed_days.is_empty(),
        "途中でやめた（STREAM_STOPPED）だけでは failed_days に入らない"
    );
    assert!(
        notes.iter().any(|n| n.contains("途中でやめた")),
        "{notes:?}"
    );

    // 日が進んで expire が走っても、失敗していないので残る
    m.today = "2026-11-08".into();
    m.expire(&mut notes);
    assert!(
        d.join("stm/2026-11-04.jsonl").exists(),
        "途中でやめただけの会話は expire で消えない"
    );
    m.finish(&mut notes);
    let _ = fs::remove_dir_all(&d);
}
