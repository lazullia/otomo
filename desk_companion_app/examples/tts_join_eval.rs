//! r163: 文の切れ目のつなぎ（`--tts-join`）の、オーナーが手で回す測り。常駐（companion）とは別の小物で、run-all.sh からは呼ばない。
//!
//! 台本 1 つを、本物の切り方（`story::split_script_with` → `SentenceSplit` / `tts_join::split_pieces`）で切り、
//! 手元の Irodori（別の処理を 1 つ立てる。声は手元の外に出さない）で全部作り、切れ目を全部測る。
//! つなぎ無し（今まで）とつなぎ有り（`--tts-join`）の 2 回。
//!
//! ```sh
//! cargo run --release --offline -p desk_companion_app --example tts_join_eval -- \
//!     --owner-run --story STORY.md --out DIR --irodori LAUNCHER [--only stats|off|on] [--pairs 6]
//! ```
//!
//! - `--latency N --runs R`: 台本の頭の段落 N 個だけを、1 つの Irodori で温め 1 回（捨てる）の後、
//!   つなぎ無し・有りを交互に R 回ずつ作り、声の出だしまで（TTFA）・作る時間・声の長さを測る（`latency.tsv`）
//! - `--owner-run` が無ければ始めない（Irodori をもう 1 つ立てるので、常駐が話している間は Mac が苦しくなる）
//! - `--out` は 0700 の置き場であること。書くもの（数・WAV）は 0600
//! - 測りの数（`boundaries-*.tsv`・`summary.txt`）に台本の文は書かない（字数と位置だけ）

use desk_companion_app::irodori::{IrodoriOptions, IrodoriVoice};
use desk_companion_app::story::{split_script_with, SCRIPT_GAP_MS};
use desk_companion_app::tts_join::{self, boundary, edges, shape, split_pieces, Boundary, Edge};
use desk_companion_app::voice::{FakeVoice, SentenceSplit, VoiceSource};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const CAPTION: &str = "落ち着いた若い女性の声で、やさしく話している。";

struct Piece {
    seg: usize,
    chars: usize,
    samples: Vec<i16>,
    rate: u32,
    synth_ms: u128,
    /// 頼んでから最初の声（空でない samples）が届くまで（ms）。Irodori は切れ端をまとめて返すので synth_ms とほぼ同じ
    ttfa_ms: u128,
    /// 作り手から届いたままの声の終わりが大きいまま止まった（声の途中で切れた。整え・下げの前）
    raw_cut: bool,
}

fn usage() -> ! {
    eprintln!("tts_join_eval --owner-run --story F --out DIR [--irodori LAUNCHER] [--only stats|off|on] [--pairs N] [--latency PARAS --runs R]");
    std::process::exit(2)
}

/// 今までの台本の読み上げの区切り（声の様子を替えない = 読点でも切る。`--split-min` の既定 8）
fn pieces_off(seg: &str) -> Vec<String> {
    SentenceSplit::<FakeVoice>::split_first(seg, 8, 8, true)
}

fn pieces_on(seg: &str) -> Vec<String> {
    split_pieces(seg, tts_join::MIN_CHARS)
}

fn write_0600(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)
}

fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * p).round() as usize]
}

fn closer_head(s: &str) -> bool {
    s.chars()
        .next()
        .is_some_and(|c| matches!(c, '」' | '』' | '）' | ')' | '…' | '―'))
}

fn stats(name: &str, segs: &[String], pieces: &[(usize, String)]) -> String {
    let mut lens: Vec<f64> = pieces
        .iter()
        .map(|(_, p)| p.chars().count() as f64)
        .collect();
    let n = lens.len();
    let comma_end = pieces.iter().filter(|(_, p)| p.ends_with('、')).count();
    let closer = pieces.iter().filter(|(_, p)| closer_head(p)).count();
    let empty = pieces.iter().filter(|(_, p)| p.trim().is_empty()).count();
    let short = pieces.iter().filter(|(_, p)| p.chars().count() < 8).count();
    let long = pieces
        .iter()
        .filter(|(_, p)| p.chars().count() > 100)
        .count();
    let open_q = pieces
        .iter()
        .filter(|(_, p)| p.matches('「').count() != p.matches('」').count())
        .count();
    let mut seg_lens: Vec<f64> = segs.iter().map(|s| s.chars().count() as f64).collect();
    format!(
        "[{name}] 段落（split_script）{} 個（字数 min {} / p50 {} / max {}）、声の切れ端 {n} 個（字数 min {} / p10 {} / p50 {} / p90 {} / max {}）\n\
         [{name}] 読点「、」で終わる切れ端 {comma_end}、閉じかっこ・…で始まる切れ端 {closer}、かっこの数が合わない切れ端 {open_q}、空 {empty}、8 字未満 {short}、100 字超 {long}\n",
        segs.len(),
        pct(&mut seg_lens, 0.0),
        pct(&mut seg_lens, 0.5),
        pct(&mut seg_lens, 1.0),
        pct(&mut lens, 0.0),
        pct(&mut lens, 0.1),
        pct(&mut lens, 0.5),
        pct(&mut lens, 0.9),
        pct(&mut lens, 1.0),
    )
}

struct Synth {
    samples: Vec<i16>,
    rate: u32,
    total_ms: u128,
    ttfa_ms: u128,
    errors: Vec<String>,
}

fn synth(v: &mut IrodoriVoice, text: &str, first: bool) -> Result<Synth, String> {
    v.set_first(first);
    let t0 = Instant::now();
    v.begin(text)?;
    v.set_first(false);
    let mut out = Vec::new();
    let mut rate = 0;
    let mut ttfa = None;
    let mut errors = Vec::new();
    loop {
        let c = v.poll();
        if !c.samples.is_empty() {
            rate = c.rate;
            ttfa.get_or_insert_with(|| t0.elapsed().as_millis());
            out.extend_from_slice(&c.samples);
        }
        if let Some(e) = v.take_error() {
            eprintln!("（作り手: {e}）");
            errors.push(e);
        }
        if c.done {
            break;
        }
        if t0.elapsed() > Duration::from_secs(400) {
            return Err("時間切れ".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let total_ms = t0.elapsed().as_millis();
    Ok(Synth {
        samples: out,
        rate,
        total_ms,
        ttfa_ms: ttfa.unwrap_or(total_ms),
        errors,
    })
}

struct Row {
    seg: usize,
    between_segs: bool,
    prev_chars: usize,
    next_chars: usize,
    b: Boundary,
    /// 前の切れ端を鳴らしている間に次ができなかった分（ms）。常駐は 1 つ目を鳴らす間に 2 つ目を作るので、これが間に足される
    stall_ms: f64,
}

fn measure(ps: &[Piece]) -> (Vec<Row>, Vec<Edge>) {
    let es: Vec<Edge> = ps.iter().map(|p| edges(&p.samples, p.rate)).collect();
    let mut rows = Vec::new();
    for i in 1..ps.len() {
        let between = ps[i].seg != ps[i - 1].seg;
        let ins = if between { SCRIPT_GAP_MS as f64 } else { 0.0 };
        let dur_prev = ps[i - 1].samples.len() as f64 * 1000.0 / ps[i - 1].rate.max(1) as f64;
        let stall = if between {
            0.0
        } else {
            (ps[i].synth_ms as f64 - dur_prev).max(0.0)
        };
        rows.push(Row {
            seg: ps[i].seg,
            between_segs: between,
            prev_chars: ps[i - 1].chars,
            next_chars: ps[i].chars,
            b: boundary(&es[i - 1], &es[i], ins),
            stall_ms: stall,
        });
    }
    (rows, es)
}

fn summary(name: &str, ps: &[Piece], rows: &[Row]) -> String {
    let inner: Vec<&Row> = rows.iter().filter(|r| !r.between_segs).collect();
    let mut gaps: Vec<f64> = inner.iter().map(|r| r.b.gap_ms).collect();
    let mut rj: Vec<f64> = inner.iter().map(|r| r.b.rms_jump_db.abs()).collect();
    let mut stalls: Vec<f64> = inner.iter().map(|r| r.stall_ms).collect();
    let clicks = rows.iter().filter(|r| r.b.click()).count();
    let cut_t = rows.iter().filter(|r| r.b.cut_tail).count();
    let cut_h = rows.iter().filter(|r| r.b.cut_head).count();
    let big_rj = inner
        .iter()
        .filter(|r| r.b.rms_jump_db.abs() >= 6.0)
        .count();
    let long_gap = inner.iter().filter(|r| r.b.gap_ms >= 700.0).count();
    let short_gap = inner.iter().filter(|r| r.b.gap_ms < 80.0).count();
    let stalled = inner.iter().filter(|r| r.stall_ms > 0.0).count();
    let total_ms: f64 = ps
        .iter()
        .map(|p| p.samples.len() as f64 * 1000.0 / p.rate.max(1) as f64)
        .sum();
    let synth_ms: u128 = ps.iter().map(|p| p.synth_ms).sum();
    let raw_cut = ps.iter().filter(|p| p.raw_cut).count();
    format!(
        "[{name}] 切れ端 {} 個・声 {:.1} 秒（作るのに {:.1} 秒）。切れ目 {} 個（段落の中 {}・段落の間 {}）\n\
         [{name}] 段落の中の間 ms: min {:.0} / p10 {:.0} / p50 {:.0} / p90 {:.0} / max {:.0}（80 ms 未満 {short_gap}・700 ms 以上 {long_gap}）\n\
         [{name}] 作り手から届いたまま終わりが大きい（声の途中で止まった）切れ端 {raw_cut}\n\
         [{name}] 鳴らす声で: プツッ（跳び ≥ {}）{clicks}、終わりが大きいまま切れる {cut_t}、頭が大きいまま始まる {cut_h}\n\
         [{name}] 大きさの跳び |dB|: p50 {:.1} / p90 {:.1} / max {:.1}（6 dB 以上 {big_rj}）\n\
         [{name}] 次の切れ端が鳴らし終えまでに間に合わない {stalled}（足りない分 p50 {:.0} / p90 {:.0} / max {:.0} ms）\n",
        ps.len(),
        total_ms / 1000.0,
        synth_ms as f64 / 1000.0,
        rows.len(),
        inner.len(),
        rows.len() - inner.len(),
        pct(&mut gaps.clone(), 0.0),
        pct(&mut gaps.clone(), 0.1),
        pct(&mut gaps.clone(), 0.5),
        pct(&mut gaps.clone(), 0.9),
        pct(&mut gaps, 1.0),
        tts_join::CLICK_JUMP,
        pct(&mut rj.clone(), 0.5),
        pct(&mut rj.clone(), 0.9),
        pct(&mut rj, 1.0),
        pct(&mut stalls.clone(), 0.5),
        pct(&mut stalls.clone(), 0.9),
        pct(&mut stalls, 1.0),
    )
}

fn tsv(rows: &[Row]) -> String {
    let mut s = String::from(
        "seg\tbetween_segs\tprev_chars\tnext_chars\tgap_ms\tjump\tclick\trms_jump_db\tcut_tail\tcut_head\tstall_ms\n",
    );
    for r in rows {
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{:.1}\t{}\t{}\t{:.2}\t{}\t{}\t{:.0}\n",
            r.seg,
            r.between_segs as u8,
            r.prev_chars,
            r.next_chars,
            r.b.gap_ms,
            r.b.jump,
            r.b.click() as u8,
            r.b.rms_jump_db,
            r.b.cut_tail as u8,
            r.b.cut_head as u8,
            r.stall_ms
        ));
    }
    s
}

/// 段落ごとに並べた声（段落の間は `SCRIPT_GAP_MS` の無音。常駐と同じ）。`only` があればその段落だけ
fn join_audio(ps: &[Piece], only: Option<usize>) -> (Vec<i16>, u32) {
    let rate = ps.iter().map(|p| p.rate).find(|&r| r > 0).unwrap_or(48_000);
    let mut out = Vec::new();
    let mut last_seg = None;
    for p in ps.iter().filter(|p| only.is_none_or(|s| p.seg == s)) {
        if last_seg.is_some_and(|s| s != p.seg) {
            out.extend(std::iter::repeat_n(
                0i16,
                (rate as u64 * SCRIPT_GAP_MS / 1000) as usize,
            ));
        }
        last_seg = Some(p.seg);
        out.extend_from_slice(&p.samples);
    }
    (out, rate)
}

/// 段落の悪さ（つなぎ無しの切れ目の数え。プツッ・切れ・大きさの跳び・間に合わない・間の外れ）
fn badness(rows: &[Row], seg: usize) -> f64 {
    rows.iter()
        .filter(|r| r.seg == seg && !r.between_segs)
        .map(|r| {
            r.b.click() as u8 as f64 * 3.0
                + (r.b.cut_tail as u8 + r.b.cut_head as u8) as f64 * 2.0
                + (r.b.rms_jump_db.abs() / 6.0).min(2.0)
                + (r.stall_ms / 500.0).min(2.0)
                + if r.b.gap_ms < 80.0 || r.b.gap_ms > 700.0 {
                    1.0
                } else {
                    0.0
                }
        })
        .sum()
}

fn spawn_ready(name: &str, launcher: &str) -> Result<IrodoriVoice, String> {
    let mut v = IrodoriVoice::spawn_with(launcher, CAPTION, IrodoriOptions::default())?;
    eprintln!("[{name}] 作り手の準備を待つ");
    let t0 = Instant::now();
    while !v.is_ready() {
        let _ = v.poll();
        if t0.elapsed() > Duration::from_secs(400) {
            return Err("作り手の準備が間に合わない".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    eprintln!("[{name}] 準備 {} ms", t0.elapsed().as_millis());
    Ok(v)
}

/// 段落を全部作る。作り手の知らせ（時間切れなど）も返す
fn synth_segs(
    name: &str,
    v: &mut IrodoriVoice,
    segs: &[String],
    join: bool,
) -> Result<(Vec<Piece>, Vec<String>), String> {
    let mut ps = Vec::new();
    let mut errs = Vec::new();
    for (si, seg) in segs.iter().enumerate() {
        let list = if join {
            pieces_on(seg)
        } else {
            pieces_off(seg)
        };
        for (k, p) in list.iter().enumerate() {
            let Synth {
                samples: mut s,
                rate,
                total_ms: ms,
                ttfa_ms,
                errors,
            } = synth(v, p, k == 0)?;
            errs.extend(errors);
            let raw_cut = edges(&s, rate).cut_tail();
            if join {
                shape(&mut s, rate);
            }
            // 常駐と同じ: 届いた声は Mac の出口・iPad の頁へ渡す前に、終わりが大きければ最後 50 ms を 0 まで下げる（r23b `--tail-fade`）
            desk_companion_app::glitch::fade_tail(
                &mut s,
                rate,
                desk_companion_app::glitch::DEFAULT_TAIL_FADE_MS,
            );
            ps.push(Piece {
                seg: si,
                chars: p.chars().count(),
                samples: s,
                rate,
                synth_ms: ms,
                ttfa_ms,
                raw_cut,
            });
        }
        eprintln!("[{name}] 段落 {}/{}", si + 1, segs.len());
    }
    Ok((ps, errs))
}

fn timeouts(errs: &[String]) -> usize {
    errs.iter().filter(|e| e.contains("時間切れ")).count()
}

fn pieces_tsv(ps: &[Piece]) -> String {
    let mut s = String::from("seg\tchars\tsynth_ms\tttfa_ms\tdur_ms\n");
    for p in ps {
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{:.0}\n",
            p.seg,
            p.chars,
            p.synth_ms,
            p.ttfa_ms,
            dur_ms(p)
        ));
    }
    s
}

fn dur_ms(p: &Piece) -> f64 {
    p.samples.len() as f64 * 1000.0 / p.rate.max(1) as f64
}

/// 短い一節の速さ: 1 つの Irodori で温め 1 回（捨てる）の後、つなぎ無し・有りを交互に `runs` 回ずつ
fn latency(
    launcher: &str,
    segs_off: &[String],
    segs_on: &[String],
    runs: usize,
    out: &Path,
) -> Result<String, String> {
    let mut v = spawn_ready("latency", launcher)?;
    let warm = pieces_off(&segs_off[0]);
    let w = synth(&mut v, &warm[0], true)?;
    let mut sum = format!(
        "[latency] 温め（捨てる）: {} 字・{} ms（作り手の知らせ {}）\n",
        warm[0].chars().count(),
        w.total_ms,
        w.errors.len()
    );
    let mut tsv = String::from(
        "run\tmode\tchars\tpieces\tfirst_ttfa_ms\tsynth_ms\taudio_ms\tstalled\tstall_max_ms\terrors\ttimeouts\n",
    );
    let mut per: [Vec<[f64; 4]>; 2] = [Vec::new(), Vec::new()];
    for r in 0..runs {
        for (mi, (name, join, segs)) in [("off", false, segs_off), ("on", true, segs_on)]
            .into_iter()
            .enumerate()
        {
            let (ps, errs) = synth_segs(name, &mut v, segs, join)?;
            let (rows, _) = measure(&ps);
            let chars: usize = ps.iter().map(|p| p.chars).sum();
            let first = ps.first().map(|p| p.ttfa_ms).unwrap_or(0);
            let synth_ms: u128 = ps.iter().map(|p| p.synth_ms).sum();
            let audio: f64 = ps.iter().map(dur_ms).sum();
            let inner: Vec<&Row> = rows.iter().filter(|r| !r.between_segs).collect();
            let stalled = inner.iter().filter(|r| r.stall_ms > 0.0).count();
            let smax = inner.iter().map(|r| r.stall_ms).fold(0.0, f64::max);
            let line = format!(
                "{}\t{name}\t{chars}\t{}\t{first}\t{synth_ms}\t{audio:.0}\t{stalled}\t{smax:.0}\t{}\t{}\n",
                r + 1,
                ps.len(),
                errs.len(),
                timeouts(&errs)
            );
            eprint!("[latency] {line}");
            tsv.push_str(&line);
            per[mi].push([first as f64, synth_ms as f64, audio, stalled as f64]);
        }
    }
    let _ = write_0600(&out.join("latency.tsv"), tsv.as_bytes());
    for (mi, name) in ["off", "on"].iter().enumerate() {
        let col = |k: usize| per[mi].iter().map(|x| x[k]).collect::<Vec<f64>>();
        let (mut a, mut b, mut c) = (col(0), col(1), col(2));
        sum.push_str(&format!(
            "[latency {name}] {} 回: 最初の声まで p50 {:.0} / p90 {:.0} ms、作る時間 p50 {:.0} / p90 {:.0} ms、声の長さ p50 {:.0} ms\n",
            per[mi].len(),
            pct(&mut a.clone(), 0.5),
            pct(&mut a, 0.9),
            pct(&mut b.clone(), 0.5),
            pct(&mut b, 0.9),
            pct(&mut c, 0.5),
        ));
    }
    sum.push_str(&format!("[latency] {}\n", v.status().unwrap_or_default()));
    Ok(sum)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut owner = false;
    let (mut story, mut out, mut launcher, mut only, mut pairs) =
        (None, None, None::<String>, None::<String>, 6usize);
    let (mut lat_paras, mut runs) = (None::<usize>, 5usize);
    let mut i = 0;
    while i < a.len() {
        let v = a.get(i + 1).cloned();
        match a[i].as_str() {
            "--owner-run" => {
                owner = true;
                i += 1;
                continue;
            }
            "--story" => story = v.map(PathBuf::from),
            "--out" => out = v.map(PathBuf::from),
            "--irodori" => launcher = v,
            "--only" => only = v,
            "--pairs" => pairs = v.and_then(|x| x.parse().ok()).unwrap_or_else(|| usage()),
            "--latency" => {
                lat_paras = Some(v.and_then(|x| x.parse().ok()).unwrap_or_else(|| usage()))
            }
            "--runs" => runs = v.and_then(|x| x.parse().ok()).unwrap_or_else(|| usage()),
            _ => usage(),
        }
        i += 2;
    }
    if !owner {
        eprintln!("--owner-run が無いので始めない（Irodori をもう 1 つ立てる手で回す測り。常駐が話していない時に）");
        std::process::exit(2)
    }
    let (Some(story), Some(out)) = (story, out) else {
        usage()
    };
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(&out).map(|m| m.permissions().mode() & 0o777);
        if m.ok() != Some(0o700) {
            eprintln!("--out は 0700 の置き場であること");
            std::process::exit(2)
        }
    }
    let text = std::fs::read_to_string(&story).unwrap_or_else(|e| {
        eprintln!("台本を読めない: {e}");
        std::process::exit(2)
    });
    let segs_off = split_script_with(&text, false);
    let segs_on = split_script_with(&text, true);
    let po: Vec<(usize, String)> = segs_off
        .iter()
        .enumerate()
        .flat_map(|(i, s)| pieces_off(s).into_iter().map(move |p| (i, p)))
        .collect();
    let pn: Vec<(usize, String)> = segs_on
        .iter()
        .enumerate()
        .flat_map(|(i, s)| pieces_on(s).into_iter().map(move |p| (i, p)))
        .collect();
    let mut sum = format!("台本 {} バイト・{} 字\n", text.len(), text.chars().count());
    sum.push_str(&stats("off", &segs_off, &po));
    sum.push_str(&stats("on", &segs_on, &pn));
    let same_segs = segs_off.len() == segs_on.len();
    sum.push_str(&format!("段落の数がつなぎ無し・有りで同じ: {same_segs}\n"));
    print!("{sum}");
    if only.as_deref() == Some("stats") {
        let _ = write_0600(&out.join("summary-stats.txt"), sum.as_bytes());
        return;
    }
    let Some(launcher) = launcher else { usage() };
    if let Some(n) = lat_paras {
        let (so, sn) = (
            &segs_off[..n.min(segs_off.len())],
            &segs_on[..n.min(segs_on.len())],
        );
        let co: usize = so.iter().map(|s| s.chars().count()).sum();
        let cn: usize = sn.iter().map(|s| s.chars().count()).sum();
        let mut s = format!("[latency] 頭の段落 {n} 個（つなぎ無し {co} 字・有り {cn} 字）\n");
        s.push_str(&latency(&launcher, so, sn, runs, &out).unwrap_or_else(|e| {
            eprintln!("[latency] 作れない: {e}");
            std::process::exit(1)
        }));
        print!("{s}");
        let _ = write_0600(&out.join("latency-summary.txt"), s.as_bytes());
        return;
    }
    let mut results: Vec<(&str, Vec<Piece>, Vec<Row>)> = Vec::new();
    for (name, join, segs) in [("off", false, &segs_off), ("on", true, &segs_on)] {
        if only.as_deref().is_some_and(|o| o != name) {
            continue;
        }
        let (ps, errs, status) = spawn_ready(name, &launcher)
            .and_then(|mut v| {
                let (ps, errs) = synth_segs(name, &mut v, segs, join)?;
                Ok((ps, errs, v.status().unwrap_or_default()))
            })
            .unwrap_or_else(|e| {
                eprintln!("[{name}] 作れない: {e}");
                std::process::exit(1)
            });
        let (rows, _) = measure(&ps);
        let mut s = summary(name, &ps, &rows);
        let mut ttfa: Vec<f64> = ps.iter().map(|p| p.ttfa_ms as f64).collect();
        s.push_str(&format!(
            "[{name}] 最初の切れ端の声まで {} ms、切れ端ごとの声まで p50 {:.0} / p90 {:.0} ms。作り手の知らせ {}（時間切れ {}）。{status}\n",
            ps.first().map(|p| p.ttfa_ms).unwrap_or(0),
            pct(&mut ttfa.clone(), 0.5),
            pct(&mut ttfa, 0.9),
            errs.len(),
            timeouts(&errs)
        ));
        let _ = write_0600(
            &out.join(format!("pieces-{name}.tsv")),
            pieces_tsv(&ps).as_bytes(),
        );
        print!("{s}");
        sum.push_str(&s);
        let _ = write_0600(
            &out.join(format!("boundaries-{name}.tsv")),
            tsv(&rows).as_bytes(),
        );
        let (all, rate) = join_audio(&ps, None);
        let _ = write_0600(&out.join(format!("full-{name}.wav")), &wav(&all, rate));
        results.push((name, ps, rows));
    }
    // 聴き比べ: つなぎ無しで悪かった段落を、つなぎ有りの同じ番号の段落と並べる（段落の数が同じときだけ）
    if results.len() == 2 && same_segs {
        let mut order: Vec<usize> = (0..segs_off.len()).collect();
        let off_rows = &results[0].2;
        order.sort_by(|&x, &y| {
            badness(off_rows, y)
                .partial_cmp(&badness(off_rows, x))
                .unwrap()
        });
        sum.push_str("聴き比べ（段落の番号・つなぎ無しの悪さ・有りの悪さ）:\n");
        for &s in order.iter().take(pairs) {
            for (name, ps, _) in &results {
                let (a, r) = join_audio(ps, Some(s));
                let _ = write_0600(&out.join(format!("pair-seg{s:02}-{name}.wav")), &wav(&a, r));
            }
            sum.push_str(&format!(
                "  seg{s:02}: off {:.1} / on {:.1}\n",
                badness(off_rows, s),
                badness(&results[1].2, s)
            ));
        }
    }
    let _ = write_0600(&out.join("summary.txt"), sum.as_bytes());
    println!(
        "{}",
        sum.lines()
            .filter(|l| l.starts_with("  seg"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}
