//! 記憶の試験。共通の道具（置き場・偽の要約・仕事の待ち・保管庫の用意）はここ、試験は内容ごとのファイル。

use super::store::mode_of;
use super::*;

mod summary;
mod guard_window;
mod versions_lock;
mod versions_run;
mod notes_and_more;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dc-mem-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

fn fake(ok: bool) -> Summarizer {
    Arc::new(move |_prompt: &str, input: &str, _stop: &AtomicBool| {
        assert!(input.starts_with("[会話の記録") || input.starts_with("[これまでの要約"));
        if ok {
            Ok("本屋で料理の本を買った。".into())
        } else {
            Err("HTTP 500".into())
        }
    })
}

fn wait_job(m: &mut Memory, notes: &mut Vec<String>) {
    for _ in 0..200 {
        m.tick(true, notes);
        if m.job.is_none() && !m.job_due {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("要約が終わらない");
}

fn counting(text: &'static str, n: Arc<std::sync::atomic::AtomicUsize>) -> Summarizer {
    Arc::new(move |_p: &str, input: &str, _stop: &AtomicBool| {
        n.fetch_add(1, Ordering::SeqCst);
        assert!(!input.contains("生の会話"), "{input}");
        Ok(text.into())
    })
}

/// やめる印が立つまで待ち、立ったら `STREAM_STOPPED` を返す作り手（2 回目以降はすぐ返す）
fn stoppable(calls: Arc<std::sync::atomic::AtomicUsize>) -> Summarizer {
    Arc::new(move |_p: &str, _i: &str, stop: &AtomicBool| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            for _ in 0..500 {
                if stop.load(Ordering::SeqCst) {
                    return Err(crate::llm_stream::STREAM_STOPPED.into());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!("やめる印が立たない");
        }
        Ok("本屋に行ったって。".into())
    })
}

fn unix_hm(day: &str, h: u32, m: u32, offset_s: i64) -> i64 {
    day_number(day).unwrap() * 86_400 - offset_s + i64::from(h * 60 + m) * 60
}

fn guard_with(
    avoid: Vec<crate::ext::QuietSpan>,
    margin_min: Option<u32>,
    busy_file: Option<PathBuf>,
    busy_stale_min: Option<u32>,
    offset_s: i64,
    clock: Arc<std::sync::atomic::AtomicI64>,
    tight: Arc<AtomicBool>,
) -> guard::Guard {
    let cfg = guard::GuardCfg {
        avoid,
        margin_min,
        busy_file,
        busy_stale_min,
        min_free_pct: 10,
        min_free_mb: 0,
    };
    guard::Guard::new(cfg, offset_s)
        .with_clock(move || clock.load(Ordering::SeqCst))
        .with_mem_probe(move || tight.load(Ordering::SeqCst))
}


struct FailReset;

impl Drop for FailReset {
    fn drop(&mut self) {
        versions::Versions::fail_after(0);
    }
}

fn wait_job_at(m: &mut Memory, now: i64, notes: &mut Vec<String>) {
    for _ in 0..400 {
        m.tick_at(now, true, false, notes);
        if m.job.is_none() && !m.job_due {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("要約が終わらない: {notes:?}");
}

fn wait_current_job_at(m: &mut Memory, now: i64, notes: &mut Vec<String>) {
    assert!(m.job.is_some(), "走っている頼みが無い: {notes:?}");
    for _ in 0..400 {
        m.tick_at(now, true, false, notes);
        if m.job.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("頼みが終わらない: {notes:?}");
}

fn wait_thread_finished(m: &Memory) {
    for _ in 0..400 {
        if m.job_thread.as_ref().is_none_or(|j| j.is_finished()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("作業スレッドが終わらない");
}

fn simple_dream_asker(fact: &'static str) -> dream::Asker {
    Arc::new(move |p: &str, _input: &str, _n, _s: &AtomicBool| {
        Ok(if p.ends_with(dream::DIARY_PROMPT) {
            "日記: 今日は紅茶の話をした。\n要約: 紅茶の話。".into()
        } else if p.ends_with(dream::FACTS_PROMPT) {
            format!("分かったこと: {fact}")
        } else if p.ends_with(dream::THREADS_PROMPT) {
            String::new()
        } else if p == dream::CLOSE_PROMPT {
            "いいえ".into()
        } else if p == dream::TIDY_PROMPT {
            String::new()
        } else {
            "相手は紅茶が好きみたい。".into()
        })
    })
}


const IMP_MD: &str = "---\nupdated: 2026-11-23\n---\n# 印象\n\n## 雰囲気\n\n- 昼ごはんの話をよくする（[[2026-11-13]]・[[2026-11-18]]）\n\n## 話題の目次\n\n- チャーハン: 昼に食べるみたい（[[2026-11-13]]・[[2026-11-18]]）\n- 天気: 気にしている（[[2026-11-13]]・[[2026-11-18]]）\n- 明日の予定: 出社（[[2026-11-18]]・[[2026-11-20]]）\n\n## 一度だけの話題\n\n- サーバー移管: 進んでいるみたい（[[2026-11-18]]）\n";

fn imp_vault(dir: &Path) -> dream::Vault {
    let v = dream::Vault::open(dir).unwrap().with_impression(true);
    for (d, t) in [
        ("2026-11-13", "天気とチャーハンの話をした。\n\n## 分かったこと\n\n- 昼ごはんはチャーハン\n- 雨が嫌い"),
        ("2026-11-18", "天気の話をした。\n\n## 分かったこと\n\n- 明日は終日出社\n- 昼ごはんはチャーハンを食べる\n\n## 続きの話\n\n- 個人のサーバー移管の進捗"),
        ("2026-11-19", "天気の話だけ。"),
        ("2026-11-20", "天気と音楽の話。"),
        ("2026-11-10", "本の話。"),
        ("2026-11-11", "映画の話。"),
        ("2026-11-12", "散歩の話。"),
        ("2026-11-14", "買い物の話。"),
    ] {
        v.write(
            &format!("{}/{d}.md", dream::DIARY_DIR),
            &format!("---\ndate: {d}\n---\n# {d}\n\n{t}\n\n[[あなたのこと]]・[[続きの話]]\n"),
        )
        .unwrap();
    }
    v.write(impression::IMPRESSION_FILE, IMP_MD).unwrap();
    v.write(dream::HEAD_FILE, "---\nupdated: 2026-11-23\n---\n# 頭の中\n\n相手は神戸に住んでいる。\n")
        .unwrap();
    v
}

fn imp_mem(name: &str) -> (PathBuf, Memory, Vec<String>) {
    let d = tmp(name);
    let mut notes = Vec::new();
    let mut m = Memory::open(&d, None, 0, Some("2026-11-24".into()), false, &mut notes).unwrap();
    let ask: dream::Asker = Arc::new(|_p, _i, _n, _s| Ok(String::new()));
    m.set_dream(ask, imp_vault(&d.join("vault")), &mut notes);
    (d, m, notes)
}
