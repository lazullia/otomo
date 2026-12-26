//! 確かめ用のコマンド: `mic-check`・`wake-check`（返事・声なし）・`echo-check`（r69。自分の声の回り込み）。
use std::path::PathBuf;
use std::time::{Duration, Instant};

use desk_companion_app::audio_out::CpalOut;
use desk_companion_app::listen::{EndpointConfig, EndpointEvent, LiveMic};
use desk_companion_app::run::Logger;
use desk_companion_app::voice::{collect_whole, VoiceSource};
use desk_companion_proto::audio::AudioBuffer;

use crate::setup::{make_rec, read_wav};
use crate::usage;

/// マイクだけを開いて、届いた量・強さ・話し始め/話し終えの見つかり方を出す。音はメモリの中だけで、すぐ消す。
pub fn mic_check(
    ep: EndpointConfig,
    seconds: u64,
    show_db: bool,
    trace: Option<&std::path::Path>,
    log: &mut Logger,
) {
    let mut mic = match LiveMic::open_default(ep) {
        Ok(m) => m,
        Err(e) => {
            log.line(format!("マイクを開けない: {e}"));
            std::process::exit(2)
        }
    };
    log.line(format!("マイク: {}（{seconds} 秒）", mic.describe));
    // r71: 窓ごとの強さを書く（感度・話し終えの合わせを、あとから同じ強さの並びで試すため）。1 行 1 窓、dB の数だけ
    let mut trace_out = trace.map(|p| {
        use std::os::unix::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(p)
            .unwrap_or_else(|e| {
                log.line(format!("強さの記録を開けない {}: {e}", p.display()));
                std::process::exit(2)
            });
        log.line(format!(
            "窓ごとの強さを書く: {}（{} ms ごと）",
            p.display(),
            mic.frame_ms()
        ));
        std::io::BufWriter::new(f)
    });
    mic.trace_levels(trace_out.is_some());
    let t = Instant::now();
    let mut last = 0u64;
    let (mut utts, mut dropped) = (0usize, 0usize);
    while t.elapsed().as_secs() < seconds {
        for e in mic.poll() {
            match e {
                // r77: mic-check は下見をしない（early_ms は live だけ）。r118: 長い話しかけの区切りも live だけ
                EndpointEvent::Pause { mut audio, .. } | EndpointEvent::Part { mut audio, .. } => {
                    audio.wipe()
                }
                // r135: 息継ぎの知らせも live だけ
                EndpointEvent::Breath { .. } => {}
                EndpointEvent::Started => log.line(format!(
                    "話し始め（強さ {:.1} dB、床 {:.1} dB）",
                    mic.level_db(),
                    mic.floor_db()
                )),
                EndpointEvent::Dropped { voiced_ms } => {
                    dropped += 1;
                    log.line(format!("短い音を捨てた（声の部分 {voiced_ms} ms）"))
                }
                EndpointEvent::Utterance {
                    mut audio,
                    voiced_ms,
                    voiced_db,
                    ..
                } => {
                    utts += 1;
                    // r46: 声の強さは --trivial-acoustic のときだけ出す（既定の記録は変えない）
                    let db = if show_db {
                        format!("、声の強さ {voiced_db:.1} dBFS")
                    } else {
                        String::new()
                    };
                    log.line(format!(
                        "話し終え（発話 {} ms、声の部分 {voiced_ms} ms{db}）",
                        audio.duration_ms()
                    ));
                    audio.wipe();
                }
            }
        }
        if let Some(w) = trace_out.as_mut() {
            use std::io::Write;
            for d in mic.take_levels() {
                let _ = writeln!(w, "{:.1}", d.max(-100.0));
            }
        }
        let s = t.elapsed().as_secs();
        if s > last {
            last = s;
            log.line(format!(
                "{s} 秒: 届いた標本 {}、最大 {}、今の強さ {:.1} dB、床 {:.1} dB",
                mic.received,
                mic.peak,
                mic.level_db(),
                mic.floor_db()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let silent = mic.received > 0 && mic.peak == 0;
    log.line(format!(
        "まとめ: 届いた標本 {}（{:.1} 秒分）、最大 {}、発話 {utts}、捨てた {dropped}{}",
        mic.received,
        mic.received as f64 / mic.rate.max(1) as f64,
        mic.peak,
        if mic.received == 0 {
            "。何も届かない（機器が動いていない）"
        } else if silent {
            "。すべて 0（マイクの許可が無いときの形）"
        } else {
            ""
        }
    ));
}

/// r19: WAV を 1 本ずつ丸ごと聞き取り、呼びかけの照合だけを数える（返事・声・窓なし）。
/// 文は既定では出さない（長さと判定だけ）。`--show-text` は作業者が作った確かめ用の WAV のときだけ使う。
pub fn wake_check(
    haas: Option<(PathBuf, PathBuf)>,
    keywords: Option<(String, desk_companion_app::wake::WakeCfg)>,
    wavs: &[PathBuf],
    cfg: &desk_companion_app::wake::WakeCfg,
    show_text: bool,
    log: &mut Logger,
) {
    use desk_companion_app::rec::RecEvent;
    use desk_companion_app::wake::{match_wake, normalize, Match};
    if wavs.is_empty() || haas.is_none() {
        usage()
    }
    let rec = make_rec(haas, None, keywords, None, log);
    log.line(format!("呼びかけの照合: {}", cfg.describe()));
    let (mut wake, mut only, mut fuzzy, mut sound, mut none, mut err) = (0, 0, 0, 0, 0, 0);
    for p in wavs {
        let (name, audio) = read_wav(p, log);
        rec.submit(audio);
        let (res, ms) = loop {
            match rec.try_event() {
                Some(RecEvent::Heard(r, ms)) => break (r, ms),
                _ => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        };
        let Ok(text) = res else {
            err += 1;
            log.line(format!("{name}: 聞き取れない（{ms} ms）"));
            continue;
        };
        let m = match_wake(cfg, &text);
        let what = match &m {
            Match::Wake {
                rest,
                fuzzy: f,
                sound: s,
            } => {
                wake += 1;
                if *f {
                    fuzzy += 1;
                }
                if *s {
                    sound += 1;
                }
                if rest.is_empty() {
                    only += 1;
                }
                format!(
                    "呼びかけ{}（用件 {} 字）",
                    if *f {
                        "（1 字違い）"
                    } else if *s {
                        "（音の近さ）"
                    } else {
                        ""
                    },
                    normalize(rest).chars().count()
                )
            }
            Match::No => {
                none += 1;
                "捨てる".to_string()
            }
        };
        log.line(format!(
            "{name}: {what}、{} 字、{ms} ms{}",
            normalize(&text).chars().count(),
            if show_text {
                format!("、文「{text}」")
            } else {
                String::new()
            }
        ));
    }
    log.line(format!(
        "まとめ: {} 本、呼びかけ {wake}（呼びかけだけ {only}、1 字違い {fuzzy}、音の近さ {sound}）、捨てる {none}、聞き取れない {err}",
        wavs.len()
    ));
}

/// live が声を出し終えてからマイクを戻すまでの間（`Config::gap_ms`。main.rs と同じ値）
pub const LIVE_GAP_MS: u64 = 700;

/// r69: 窓ごとの強さから見た回り込みの数。床は声を出す前の静かな間の中央
#[derive(Debug, Clone, PartialEq)]
pub struct EchoStats {
    pub floor_db: f32,
    /// 声を出している間の強さ（中央・最大、dBFS）
    pub during_med_db: f32,
    pub during_max_db: f32,
    /// 声を出している間で「声」とみなす窓（床 + start_db より上）の割合（%）
    pub voiced_pct: u32,
    /// 「声」とみなす窓だけの RMS（dBFS。無ければ -100）。割り込みの強さのしきい値と比べる
    pub voiced_db: f32,
    /// 出し始めてから初めて「声」の窓が来るまで（ms。来なければ None）
    pub delay_ms: Option<u64>,
    /// 出し終えてから最後の「声」の窓まで（ms。0 は出し終えた時に静か）
    pub tail_ms: u64,
}

fn median(v: &[f32]) -> f32 {
    if v.is_empty() {
        return -100.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[s.len() / 2]
}

/// `levels` は窓ごとの強さ。`[..start]` が出す前の静かな間、`[start..end]` が出している間、`[end..]` が出し終えたあと。
/// 床は live と同じく `ep.floor_min_db` より下げない
pub fn echo_stats(
    levels: &[f32],
    start: usize,
    end: usize,
    frame_ms: u64,
    ep: &EndpointConfig,
) -> EchoStats {
    let levels: Vec<f32> = levels.iter().map(|d| d.max(-100.0)).collect();
    let levels = levels.as_slice();
    let start_db = ep.start_db;
    let start = start.min(levels.len());
    let end = end.clamp(start, levels.len());
    let floor_db = median(&levels[..start]).max(ep.floor_min_db);
    let thr = floor_db + start_db;
    let during = &levels[start..end];
    let voiced: Vec<f32> = during.iter().copied().filter(|d| *d > thr).collect();
    let voiced_db = if voiced.is_empty() {
        -100.0
    } else {
        let p = voiced
            .iter()
            .map(|d| 10f64.powf(*d as f64 / 10.0))
            .sum::<f64>()
            / voiced.len() as f64;
        (10.0 * p.log10()) as f32
    };
    let delay_ms = levels[start..]
        .iter()
        .position(|d| *d > thr)
        .map(|i| i as u64 * frame_ms);
    let tail_ms = levels[end..]
        .iter()
        .rposition(|d| *d > thr)
        .map(|i| (i as u64 + 1) * frame_ms)
        .unwrap_or(0);
    EchoStats {
        floor_db,
        during_med_db: median(during),
        during_max_db: during.iter().copied().fold(-100.0, f32::max),
        voiced_pct: (voiced.len() * 100).checked_div(during.len()).unwrap_or(0) as u32,
        voiced_db,
        delay_ms,
        tail_ms,
    }
}

fn pump(mic: &mut LiveMic, levels: &mut Vec<f32>, ms: u64) -> Vec<EndpointEvent> {
    let t = Instant::now();
    let mut ev = Vec::new();
    while t.elapsed().as_millis() < ms as u128 {
        ev.extend(mic.poll());
        levels.extend(mic.take_levels());
        std::thread::sleep(Duration::from_millis(10));
    }
    ev
}

/// r69: 自分の声をスピーカーから出しながらマイクの強さを測り、回り込みの強さ・遅れ・残る長さを出す。
/// そのあと live と同じに（出している間は止め、出し終えて 700 ms で戻す）もう一度出し、戻したあとに自分の声を拾うかを見る。
/// 音はメモリの中だけで、すぐ消す。記録には強さの数だけを書く（文も書かない）
pub fn echo_check(
    voice: &mut dyn VoiceSource,
    ep: EndpointConfig,
    texts: &[String],
    barge_db: f32,
    log: &mut Logger,
) {
    let out = match CpalOut::open_default() {
        Ok(o) => o,
        Err(e) => {
            log.line(format!("出力の機器を開けない: {e}"));
            std::process::exit(2)
        }
    };
    let mut mic = match LiveMic::open_default(ep) {
        Ok(m) => m,
        Err(e) => {
            log.line(format!("マイクを開けない: {e}"));
            std::process::exit(2)
        }
    };
    log.line(format!("出力: {}", out.describe()));
    log.line(format!("マイク: {}", mic.describe));
    log.line(format!(
        "声を {} 本、それぞれ 2 回出す（1 回目: マイクを開けたまま測る、2 回目: live と同じに止めて {LIVE_GAP_MS} ms で戻す）。しきい値は床 + {:.0} dB",
        texts.len(),
        ep.start_db
    ));
    mic.trace_levels(true);
    let fm = mic.frame_ms();
    let mut levels = Vec::new();
    pump(&mut mic, &mut levels, 1500);
    let (mut worst_tail, mut picked, mut max_voiced) = (0u64, 0usize, -100f32);
    for (k, text) in texts.iter().enumerate() {
        let (mut samples, rate, ms) = collect_whole(voice, text, 120);
        if samples.is_empty() || rate == 0 {
            log.line(format!("{}: 声を作れない（{ms} ms）。飛ばす", k + 1));
            continue;
        }
        let buf = AudioBuffer::new(rate, std::mem::take(&mut samples));
        // 1 回目: マイクを開けたまま
        levels.clear();
        pump(&mut mic, &mut levels, 1200);
        let start = levels.len();
        let play = match out.start(&buf) {
            Ok(p) => p,
            Err(e) => {
                log.line(format!("声を出せない: {e}"));
                std::process::exit(2)
            }
        };
        while !play.finished() {
            mic.poll();
            levels.extend(mic.take_levels());
            std::thread::sleep(Duration::from_millis(10));
        }
        let end = levels.len();
        pump(&mut mic, &mut levels, 3000);
        drop(play);
        let st = echo_stats(&levels, start, end, fm, &ep);
        worst_tail = worst_tail.max(st.tail_ms);
        max_voiced = max_voiced.max(st.voiced_db);
        log.line(format!(
            "{} 回目の声（{} 字、{} ms）開けたまま: 床 {:.1} dB / 出している間 中央 {:.1}・最大 {:.1} dB、声とみなす窓 {}%（その強さ {:.1} dBFS）/ 出し始めから {} / 出し終えてから {} ms 残った{}",
            k + 1,
            text.chars().count(),
            buf.duration_ms(),
            st.floor_db,
            st.during_med_db,
            st.during_max_db,
            st.voiced_pct,
            st.voiced_db,
            st.delay_ms
                .map(|d| format!("{d} ms で届いた"))
                .unwrap_or_else(|| "しきい値を超えない".into()),
            st.tail_ms,
            if st.tail_ms > LIVE_GAP_MS {
                format!("（{LIVE_GAP_MS} ms より長い）")
            } else {
                String::new()
            }
        ));
        // 2 回目: live と同じに
        pump(&mut mic, &mut levels, 1200);
        mic.set_muted(true);
        let play = match out.start(&buf) {
            Ok(p) => p,
            Err(e) => {
                log.line(format!("声を出せない: {e}"));
                std::process::exit(2)
            }
        };
        while !play.finished() {
            mic.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(LIVE_GAP_MS));
        drop(play);
        mic.set_muted(false);
        levels.clear();
        let ev = pump(&mut mic, &mut levels, 3000);
        let (mut started, mut utt, mut dropped) = (0, 0, 0);
        for e in ev {
            match e {
                EndpointEvent::Pause { mut audio, .. } | EndpointEvent::Part { mut audio, .. } => {
                    audio.wipe()
                }
                EndpointEvent::Started => started += 1,
                EndpointEvent::Utterance { mut audio, .. } => {
                    utt += 1;
                    audio.wipe();
                }
                EndpointEvent::Dropped { .. } => dropped += 1,
                // r135: 息継ぎの知らせは live だけ（breath_ms は live でしか入れない）
                EndpointEvent::Breath { .. } => {}
            }
        }
        let first: Vec<f32> = levels.iter().take((1000 / fm) as usize).copied().collect();
        if started > 0 {
            picked += 1;
        }
        log.line(format!(
            "{} 回目の声 live と同じ: 戻して 1 秒の最大 {:.1} dB（床 {:.1} dB）、話し始め {started}・話し終え {utt}・短くて捨てた {dropped}{}",
            k + 1,
            first.iter().copied().fold(-100.0, f32::max),
            mic.floor_db(),
            if started > 0 { "。自分の声を拾った" } else { "" }
        ));
        let mut b = buf;
        b.wipe();
    }
    mic.trace_levels(false);
    log.line(format!(
        "まとめ: 出し終えてから残った最長 {worst_tail} ms（live は {LIVE_GAP_MS} ms でマイクを戻す）、live と同じ形で自分の声を拾った {picked}/{} 回、回り込みの声の強さ 最大 {max_voiced:.1} dBFS（--barge-in-db {barge_db:.0}{}）",
        texts.len(),
        if max_voiced > barge_db {
            "より強いので、--barge-in を付けると自分の声で止まりうる"
        } else {
            "より弱い"
        }
    ));
    if mic.peak == 0 {
        log.line("マイクの標本がすべて 0（マイクの許可が無いときの形）。ターミナル.app から動かしてください".into());
    }
}

/// r101: 標準入力の 1 行 1 文を、常駐と同じ決まりで判定して、タブ区切りで出す（声・マイク・LLM なし）。
/// 列: 文・頭の呼びかけ（用件の字数、無ければ -）・文の終わりの呼びかけ（用件の字数、無ければ -）・切れ端か・話し終えの見立て
pub fn text_check(cfg: &desk_companion_app::wake::WakeCfg) {
    use desk_companion_app::wake::{match_tail, match_wake, normalize, Match};
    use std::io::BufRead;
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let t = line.trim_end_matches(['\r', '\n']);
        let head = match match_wake(cfg, t) {
            Match::Wake { rest, .. } => normalize(&rest).chars().count().to_string(),
            Match::No => "-".into(),
        };
        let tail = match_tail(cfg, t)
            .map(|r| normalize(&r).chars().count().to_string())
            .unwrap_or_else(|| "-".into());
        println!(
            "{t}\t{head}\t{tail}\t{}\t{}",
            desk_companion_app::fragment::is_fragment(t),
            desk_companion_app::turn_end::classify(t).label()
        );
    }
}

/// r109: `companion digest-check`。Grok Bot の置き場を読むだけ（移さない・印を付けない・状態ファイルを書かない）で、
/// 数えと、朝の一言に添える文・ラジオで読む文（文は `--log-text` のときだけ）を出す
pub fn digest_check(
    cfg: desk_companion_app::grokbot::DigestCfg,
    sim_clock: Option<(u32, u32, u32)>,
    sim_speed: u32,
    log: &mut Logger,
) {
    let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
    let clock = crate::notice_clock(sim_clock, sim_speed, off);
    let mut g = desk_companion_app::grokbot::Digest::new(cfg, off);
    log.line(format!(
        "Grok Bot のまとめ（r109、確かめ）: {}",
        g.describe()
    ));
    let mut notes = Vec::new();
    let (sc, morning, radio) = g.preview(clock.now(), &mut notes);
    notes.into_iter().for_each(|n| log.line(n));
    log.line(format!("数え: {}", sc.summary()));
    match morning {
        Some(m) => log.line(format!("朝の一言に添える文: {}", log.said(&m))),
        None => log.line("朝の一言に添える文: なし".into()),
    }
    if radio.pieces.is_empty() && radio.more == 0 {
        log.line("ラジオで読む文: なし".into());
    } else {
        let part = desk_companion_app::radio::digest_part(&radio.pieces, radio.more);
        log.line(format!(
            "ラジオで読む文（{} 件・ほか {} 件）: {}",
            radio.pieces.len(),
            radio.more,
            log.said(&part)
        ));
    }
}

pub fn search_judge_eval(items: &std::path::Path, log: &mut Logger) {
    let src = match std::fs::read_to_string(items) {
        Ok(s) => s,
        Err(e) => {
            log.line(format!("問いの束を読めない（{}）: {e}", items.display()));
            std::process::exit(2);
        }
    };
    let o = desk_companion_app::search_judge::eval_jsonl(&src);
    log.line(format!("調べるかの判断（{}）", items.display()));
    log.line(format!("全体 {}", o.all.line()));
    for (k, t) in &o.by_kind {
        log.line(format!("  {k}: {}", t.line()));
    }
    if o.bad_lines > 0 {
        log.line(format!("読めなかった行 {}", o.bad_lines));
    }
    for w in &o.wrong {
        log.line(w.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_stats_floor_delay_tail() {
        // 静か 10 窓（-60）→ 出している 10 窓（最初の 2 窓は静か、あと -30）→ 出し終えて 3 窓 -30、そのあと静か
        let mut v = vec![-60.0; 10];
        v.extend([-60.0, -60.0]);
        v.extend([-30.0; 8]);
        v.extend([-30.0; 3]);
        v.extend([-60.0; 20]);
        let ep = EndpointConfig::default();
        let s = echo_stats(&v, 10, 20, 20, &ep);
        assert_eq!(s.floor_db, -60.0);
        assert_eq!(s.delay_ms, Some(40));
        assert_eq!(s.tail_ms, 60);
        assert_eq!(s.voiced_pct, 80);
        assert!((s.voiced_db + 30.0).abs() < 0.01);
        let quiet = echo_stats(&[-60.0; 30], 10, 20, 20, &ep);
        assert_eq!(
            (quiet.delay_ms, quiet.tail_ms, quiet.voiced_pct),
            (None, 0, 0)
        );
        assert_eq!(quiet.voiced_db, -100.0);
        // 許可が無いときの 0 ばかり（-180 dB）は -100 で止め、床は下限の -60
        let zero = echo_stats(&[-180.0; 30], 10, 20, 20, &ep);
        assert_eq!((zero.floor_db, zero.during_max_db), (-60.0, -100.0));
    }
}
