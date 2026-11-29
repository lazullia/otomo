//! r180: `companion live` の通し（`run()` の聞く→考える→話す）。マイクは作った WAV、聞き取りは `--scripted`、
//! 声は `--fake`、音の出口は `--audio-null`（機器を開かない）、返事は偽の LLM の HTTP。llama-server・マイク・スピーカーは使わない。
//! 記録から要の行だけを抜き、時刻と数字をならした並び（`trace`）を比べる。`run()` を切り分けるときの前後の比べに使う。
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

const OK_REPLY: &str = "そうなんだね、よかったね。";

struct Fake {
    addr: String,
    bodies: Arc<Mutex<Vec<String>>>,
}

/// 返事の頼みには決まった返事を返す（`"stream":true` なら SSE）。届いた本文は覚えておく
fn fake_llm() -> Fake {
    fake_llm_with(OK_REPLY)
}

/// 返事の文を決めた偽の LLM
fn fake_llm_with(reply: &'static str) -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let b2 = bodies.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; len];
            let _ = r.read_exact(&mut body);
            let body = String::from_utf8_lossy(&body).to_string();
            let streamed = body.contains("\"stream\":true");
            b2.lock().unwrap().push(body);
            let mut s = s;
            if streamed {
                let d = serde_json::json!({"choices":[{"delta":{"content":reply}}]});
                let f = serde_json::json!({"choices":[{"delta":{},"finish_reason":"stop"}]});
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {d}\n\ndata: {f}\n\ndata: [DONE]\n\n"
                );
                continue;
            }
            let resp = serde_json::json!({"choices":[{"message":{"role":"assistant","content":reply},"finish_reason":"stop"}]}).to_string();
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}",
                resp.len()
            );
        }
    });
    Fake { addr, bodies }
}

/// 返事の頼み（起動時の `/tokenize` を除く）
fn replies(f: &Fake) -> Vec<String> {
    f.bodies
        .lock()
        .unwrap()
        .iter()
        .filter(|b| b.contains("\"messages\""))
        .cloned()
        .collect()
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("dc-runtest-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 16 kHz・mono の WAV（無音 0.5 s・220 Hz 1.2 s・無音 1.5 s）。声ではない作った音
fn tone_wav(p: &Path) {
    let rate = 16_000u32;
    let mut s: Vec<i16> = vec![0; rate as usize / 2];
    let n = rate as usize * 12 / 10;
    s.extend((0..n).map(|i| {
        let t = i as f32 / rate as f32;
        ((t * 220.0 * std::f32::consts::TAU).sin() * 8000.0) as i16
    }));
    s.extend(std::iter::repeat_n(0, rate as usize * 3 / 2));
    let data = (s.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend(b"RIFF");
    b.extend((36 + data).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend((rate * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend(data.to_le_bytes());
    for v in s {
        b.extend(v.to_le_bytes());
    }
    std::fs::write(p, b).unwrap();
}

/// live を回す。戻り値は記録のファイル
fn live(fake: &Fake, texts: &str, extra: &[&str], work: &Path, tag: &str) -> String {
    let wavs: Vec<PathBuf> = (0..texts.split('|').count())
        .map(|i| {
            let p = work.join(format!("{tag}-{i}.wav"));
            tone_wav(&p);
            p
        })
        .collect();
    let log = work.join(format!("log-{tag}.txt"));
    let o = Command::new(env!("CARGO_BIN_EXE_companion"))
        .current_dir(work)
        .args(["live", "--scripted", texts, "--mic-wav"])
        .args(&wavs)
        .args([
            "--mic-gap",
            "1000",
            "--wake-off",
            "--fake",
            "--audio-null",
            "--no-warm",
            "--no-llm-warm",
            "--no-context",
            "--no-backchannel",
            "--llm-http",
            &fake.addr,
            "--log",
        ])
        .arg(&log)
        .args(extra)
        .output()
        .expect("companion を動かせない");
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success(), "{err}");
    std::fs::read_to_string(&log).unwrap_or_default()
}

/// 要の行だけを、先頭の時刻を外し、数字を # にならして並べる
fn trace(log: &str) -> Vec<String> {
    const KEYS: [&str; 10] = [
        "--- ",
        "話し始め（",
        "話し終え（",
        "聞き取り: 「",
        "聞き取り（",
        "返答の文",
        "話すときの感情",
        "声を作り終えた",
        "結果: ",
        "記憶: ",
    ];
    log.lines()
        .filter_map(|l| {
            let t = l.trim_start();
            let body = t.split_once("ms ").map(|(_, b)| b).unwrap_or(t);
            KEYS.iter().any(|k| body.starts_with(k)).then(|| {
                let mut out = String::new();
                let mut prev = false;
                for c in body.chars() {
                    let d = c.is_ascii_digit() || c == '.' && prev;
                    if !(d && prev) {
                        out.push(if d { '#' } else { c });
                    }
                    prev = d;
                }
                out
            })
        })
        .collect()
}

#[test]
fn live_two_turns_listen_think_speak() {
    let w = tmpdir("two");
    let f = fake_llm();
    let log = live(&f, "今日は暑いね|チャーハン食べた", &["--log-text"], &w, "a");
    assert!(log.contains("音の出口: null（機器を開かない）"), "{log}");
    let got = trace(&log);
    let want = [
        "--- # 回目（マイクで待っている）---",
        "話し始め（強さ -# dB、床 -# dB）",
        "話し終え（発話 # ms、声の部分 # ms）。聞き取りに渡した",
        "聞き取り: 「今日は暑いね」（# ms）",
        "返答の文（LLM、# ms）: 「そうなんだね、よかったね。」",
        "話すときの感情: 嬉しい（表情 にこにこ）",
        "声を作り終えた（# ms 分、届いた回数 #、大きさ -# dBFS（山 -#））",
        "--- # 回目（マイクで待っている）---",
        "話し始め（強さ -# dB、床 -# dB）",
        "話し終え（発話 # ms、声の部分 # ms）。聞き取りに渡した",
        "聞き取り: 「チャーハン食べた」（# ms）",
        "返答の文（LLM、# ms）: 「そうなんだね、よかったね。」",
        "話すときの感情: 嬉しい（表情 にこにこ）",
        "声を作り終えた（# ms 分、届いた回数 #、大きさ -# dBFS（山 -#））",
        // WAV を流し終えるまで次を待つ
        "--- # 回目（マイクで待っている）---",
    ];
    let got_main: Vec<&str> = got
        .iter()
        .map(|s| s.as_str())
        .filter(|s| !s.starts_with("結果: "))
        .collect();
    assert_eq!(got_main, want, "{log}");
    assert_eq!(
        got.iter().filter(|s| s.starts_with("結果: 応答の時間")).count(),
        2,
        "{log}"
    );
    // 2 回目の頼みには 1 回目のやりとりが入る
    let r = replies(&f);
    assert_eq!(r.len(), 2, "{r:?}");
    assert!(r[0].contains("今日は暑いね") && !r[0].contains("チャーハン"));
    assert!(r[1].contains("今日は暑いね") && r[1].contains("チャーハン食べた"));
    let _ = std::fs::remove_dir_all(&w);
}

/// 記憶の思い出しが live の流れでも返事の頼みに入る（`run()` の中の記憶の通り道）
#[test]
fn live_memory_recall_reaches_reply() {
    const OLD: &str = "蕎麦屋のきゃなりーてんぷらを食べた。";
    let w = tmpdir("recall");
    let d = w.join("mem");
    let s = desk_companion_app::memory::Store::open_in(&d, true).unwrap();
    s.save_summary(&desk_companion_app::memory::Summary {
        date: "2026-10-20".into(),
        text: OLD.into(),
        turns: 3,
        ext: None,
    })
    .unwrap();
    let f = fake_llm();
    let log = live(
        &f,
        "やあ|この前の蕎麦屋の天ぷら、おいしかった",
        &[
            "--memory-dir",
            d.to_str().unwrap(),
            "--memory-daily",
            "--memory-recall",
            "--memory-today",
            "2026-11-09",
        ],
        &w,
        "m",
    );
    let r = replies(&f);
    assert_eq!(r.len(), 2, "{log}");
    assert!(!r[0].contains("覚えていること"), "1 回目は当たらない");
    assert!(
        r[1].contains("覚えていること") && r[1].contains("蕎麦屋のきゃなりー"),
        "{}",
        r[1]
    );
    assert!(log.contains("思い出す語が当たった"), "{log}");
    assert!(!log.contains("きゃなりー"), "本文を記録に出さない");
    let _ = std::fs::remove_dir_all(&w);
}

/// 声の「明日のお薬を21時にして」が live の流れで時刻の差し替えに届き、LLM には渡らない。置き場と Discord にも書く
#[test]
fn live_voice_schedule_sets_tomorrow_medicine() {
    let w = tmpdir("sched");
    let state = w.join("schedule.tsv");
    let reports = w.join("reports");
    let f = fake_llm();
    let log = live(
        &f,
        "明日のお薬を21時にして|明日のお薬何時だっけ？",
        &[
            "--log-text",
            "--medicine",
            "--medicine-state",
            "off",
            "--medicine-report-dir",
            reports.to_str().unwrap(),
            "--voice-schedule-state",
            state.to_str().unwrap(),
        ],
        &w,
        "s",
    );
    let said: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("返答の文（時刻の差し替えの決めた文）"))
        .collect();
    assert_eq!(said.len(), 2, "{log}");
    assert!(said[0].contains("のお薬は、21時に声をかけるね。"), "{log}");
    assert!(said[1].contains("のお薬は21時だよ。いつもは20時だね。"), "{log}");
    assert!(replies(&f).is_empty(), "LLM には頼まない");
    let tsv = std::fs::read_to_string(&state).unwrap();
    assert!(tsv.starts_with("v1\nmedicine\t") && tsv.ends_with("\t21:00\n"), "{tsv}");
    assert_eq!(std::fs::read_dir(&reports).unwrap().count(), 1, "Discord への知らせ 1 件");
    let _ = std::fs::remove_dir_all(&w);
}

/// 声の「毒多めでいいよ」で毒の強さを替え（LLM には頼まない）、次の返事の頼みから多めの文が入る。置き場にも残る
#[test]
fn live_tone_changes_by_voice() {
    let w = tmpdir("tone");
    let state = w.join("tone.txt");
    let f = fake_llm();
    let log = live(
        &f,
        "今日は暑いね|毒多めでいいよ|チャーハン食べた",
        &["--log-text", "--tone", "normal", "--tone-state", state.to_str().unwrap()],
        &w,
        "t",
    );
    let said: Vec<&str> = log.lines().filter(|l| l.contains("返答の文（毒の強さの決めた文）")).collect();
    assert_eq!(said.len(), 1, "{log}");
    assert!(said[0].contains("毒多めでいくから"), "{log}");
    assert!(log.contains("毒の強さ: ふつう → 毒多め"), "{log}");
    let r = replies(&f);
    assert_eq!(r.len(), 2, "決めた文の回は LLM に頼まない: {log}");
    assert!(r[0].contains("ときどき軽い毒や嫌味") && !r[0].contains("毒や嫌味を多めに"), "1 回目はふつう");
    assert!(r[1].contains("毒や嫌味を多めに"), "替えたあとは多め");
    assert_eq!(std::fs::read_to_string(&state).unwrap(), "spicy\n");
    let _ = std::fs::remove_dir_all(&w);
}

/// 声の「これからずっと夜のふりかえりを22時にして」で、ずっとの分を置き場に書き、聞かれたら答える
#[test]
fn live_voice_schedule_sets_always_evening() {
    let w = tmpdir("sched-always");
    let state = w.join("schedule.tsv");
    let f = fake_llm();
    let log = live(
        &f,
        "これからずっと夜のふりかえりを22時にして|いつもの夜のふりかえり何時？",
        &[
            "--log-text",
            "--evening-recap",
            "--voice-schedule-state",
            state.to_str().unwrap(),
        ],
        &w,
        "s",
    );
    let said: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("返答の文（時刻の差し替えの決めた文）"))
        .collect();
    assert_eq!(said.len(), 2, "{log}");
    assert!(said[0].contains("わかった。これから毎日、夜のふりかえりは22時に話すね。"), "{log}");
    assert!(said[1].contains("いつもの夜のふりかえりは22時だよ。元は21時半だね。"), "{log}");
    assert!(log.contains("時刻の差し替え: ずっと の夜のふりかえりを22:00 にした"), "{log}");
    assert_eq!(std::fs::read_to_string(&state).unwrap(), "v1\nevening\tdefault\t22:00\n");
    let _ = std::fs::remove_dir_all(&w);
}

/// r180: `--audio-null` の出口は機器を開かず、実際の時間の速さで進み、鳴らし終える
/// （Discord の中継の大域の値に触れる単体の試験と同じ処理で走らせないよう、ここに置く）
/// 話している途中に次の声が来たら止めて聞く（`--barge-in`。`Phase::Speaking` の割り込みの道）。
/// 返事の声を長く（約 6 秒）して、間を短くすると、話している間に次の WAV が届く
#[test]
fn live_barge_in_stops_and_listens() {
    let w = tmpdir("barge");
    let f = fake_llm_with(
        "そうなんだね、今日は本当に暑かったよね。お水をたくさん飲んで、ゆっくり休んでね。",
    );
    let log = live(
        &f,
        "今日は暑いね|ちょっと待って",
        &["--log-text", "--barge-in", "--mic-gap", "300"],
        &w,
        "a",
    );
    let keys = [
        "聞き取り: 「今日は暑いね」",
        "割り込み: 話している途中に声が来たので声を止めて聞く",
        "--- 2 回目（割り込み。マイクで聞いている）---",
        "止めた声の残りを受け流し終えた",
        "聞き取り: 「ちょっと待って」",
        "割り込み: どこまで話したかを添えた「",
    ];
    // この順に出る
    let mut at = 0;
    for k in keys {
        let i = log[at..].find(k).unwrap_or_else(|| panic!("{k} が無い:\n{log}"));
        at += i + k.len();
    }
    // 2 回目の頼みには、割り込んだ文が入る
    let r = replies(&f);
    assert_eq!(r.len(), 2, "{r:?}");
    assert!(r[1].contains("ちょっと待って"), "{}", r[1]);
    let _ = std::fs::remove_dir_all(&w);
}

#[test]
fn null_out_plays_in_real_time() {
    let o = desk_companion_app::audio_out::CpalOut::open_null();
    assert!(o.describe().starts_with("null"));
    let t = std::time::Instant::now();
    let mut s = o.start_stream(16_000).unwrap();
    s.push(&vec![1000i16; 3_200]);
    s.finish();
    while !s.finished() {
        assert!(t.elapsed() < std::time::Duration::from_secs(3), "終わらない");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let e = t.elapsed().as_millis();
    assert!((180..1500).contains(&e), "200 ms 分が {e} ms");
    assert!((195..=200).contains(&s.position_ms()), "{}", s.position_ms());
    assert!(s.first_sound().is_some());
    drop(s);
    let pb = o
        .start(&desk_companion_proto::audio::AudioBuffer::new(16_000, vec![0; 1_600]))
        .unwrap();
    while !pb.finished() {
        assert!(t.elapsed() < std::time::Duration::from_secs(4), "終わらない");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(pb.duration_ms(), 100);
}

#[test]
fn live_touch_prepares_lines_and_keeps_talk_the_same() {
    let w = tmpdir("touch");
    let f = fake_llm();
    let log = live(&f, "今日は暑いね", &["--log-text", "--touch"], &w, "t");
    let made = log
        .lines()
        .filter(|l| l.contains("なでる・つつくの一言「") && l.contains("前もって作った"))
        .count();
    assert_eq!(made, desk_companion_app::touch::all_lines().count(), "{log}");
    assert!(log.contains("なでる・つつく（--touch。既定はオフ）"), "{log}");
    assert!(log.contains("聞き取り: 「今日は暑いね」"), "{log}");
    assert!(log.contains("返答の文（LLM"), "{log}");
    assert!(!log.contains("--- なでる・つつく（"), "触っていなければ返さない: {log}");
    let plain = live(&f, "今日は暑いね", &["--log-text"], &w, "p");
    assert!(!plain.contains("なでる・つつく"), "既定オフ: {plain}");
    let _ = std::fs::remove_dir_all(&w);
}

#[test]
fn live_heard_doubt_hints_short_words_and_asks_back_on_odd_text() {
    let w = tmpdir("doubt");
    let f = fake_llm();
    let log = live(&f, "電気|今日は暑いね", &["--log-text", "--heard-doubt"], &w, "s");
    assert!(log.contains("聞き取りの疑い（--heard-doubt。既定はオフ）"), "{log}");
    assert!(log.contains("聞き取りの疑い（短い一言、2 字）なので、深読みしないよう返事の頼みに注を添える"), "{log}");
    let bodies = replies(&f);
    assert_eq!(bodies.len(), 2, "{log}");
    assert!(bodies[0].contains("聞き取りの注"), "{}", bodies[0]);
    assert!(!bodies[1].contains("聞き取りの注"), "{}", bodies[1]);
    let made = log
        .lines()
        .filter(|l| l.contains("聞き返しの一言「") && l.contains("前もって作った"))
        .count();
    assert_eq!(made, desk_companion_app::heard_doubt::all_lines().count(), "{log}");

    let g = fake_llm();
    let odd = live(&g, "我们走吧", &["--log-text", "--heard-doubt"], &w, "o");
    assert!(odd.contains("聞き取りの疑い（日本語に無い字、4 字）なので、決めた文で一言聞き返して窓を開ける"), "{odd}");
    assert!(
        odd.contains(&format!(
            "返答の文（聞き返しの決めた文）: 「{}」",
            desk_companion_app::heard_doubt::ASK_LINES[0]
        )),
        "{odd}"
    );
    assert!(replies(&g).is_empty(), "聞き返しは LLM に頼まない");

    let p = fake_llm();
    let plain = live(&p, "電気", &["--log-text"], &w, "p");
    assert!(!plain.contains("聞き取りの疑い"), "既定オフ: {plain}");
    assert!(replies(&p).iter().all(|b| !b.contains("聞き取りの注")));
    let _ = std::fs::remove_dir_all(&w);
}
