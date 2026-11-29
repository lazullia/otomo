//! r162: `companion asr-eval`。オーナーがターミナルから動かしたときだけ、台本を 1 文ずつ読んで録り、
//! live と同じ Haas（同じ読み込み・同じ聞き直し `--haas-keywords`）で聞き取って字の誤りを出す。
//! live・run-all.sh からは呼ばない。`--score-only DIR` と、端末でない標準入力のときはマイクを開かない。
//! 録った音・正しい文・結果は置き場（0700）に 0600 で書くだけ。送らない
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use desk_companion_app::asr_eval::{
    self, default_root, inside_git, new_session_dir, record_session, score_session, session_name,
    write_report, Heard, Recorder, RetryInfo, SessionCfg, Transcribe,
};
use desk_companion_app::listen::{EndpointConfig, LiveMic};
use desk_companion_app::rec::{RecEvent, RecWorker};
use desk_companion_app::run::Logger;
use desk_companion_proto::audio::AudioBuffer;

use crate::args::AsrKeywords;
use crate::setup::{keyword_retry, make_rec, HAAS_KEYWORDS_ALPHA};

/// 1 文の聞き取りを待つ上限
const TRANSCRIBE_LIMIT: Duration = Duration::from_secs(60);

pub struct AsrOpt {
    pub out: Option<PathBuf>,
    pub freeform: bool,
    pub score_only: Option<PathBuf>,
    /// 測る用の聞き直しの形（既定は live と同じ）
    pub kw: AsrKeywords,
    /// 結果を書く置き場（既定は録った置き場）
    pub score_out: Option<PathBuf>,
    /// r162 の追い 3: 別に動かした聞き取りの文（JSONL）で採点する。Haas は読み込まない
    pub hyps: Option<PathBuf>,
    /// r164: 録る台本のファイル（1 行 1 文）。無ければ内蔵の 50 文（`asr_eval::SCRIPT`）
    pub prompts: Option<PathBuf>,
}

/// 寄せる言葉の書き方: asr-eval では「|」で区切るといくつも（Haas の keywords は 1 行に 1 つ）
pub fn keyword_lines(s: &str) -> String {
    s.split('|')
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// どの聞き取りで採点するか（asr-eval だけ）
#[derive(Debug, Clone, PartialEq)]
pub enum EvalRec {
    /// live と同じ（[`make_rec`]: 短い文だけ聞き直す・強さ 1.0）。`--asr-keywords-*` を付けないときはいつもこれ
    Live,
    /// 寄せない（聞き直しもしない）
    Off,
    /// live と同じ聞き直しだが強さを変える
    Retry(f32),
    /// どの文も最初から寄せて 1 度だけ聞く（測る用。live には無い）
    All(f32),
}

pub fn eval_rec(kw: &AsrKeywords) -> EvalRec {
    let alpha = kw.alpha.unwrap_or(HAAS_KEYWORDS_ALPHA);
    if kw.off {
        EvalRec::Off
    } else if kw.all {
        EvalRec::All(alpha)
    } else if kw.alpha.is_some() {
        EvalRec::Retry(alpha)
    } else {
        EvalRec::Live
    }
}

/// どの文も寄せて聞く（`--asr-keywords-all`。asr-eval だけ）
struct AlwaysKeywords {
    h: desk_companion_haas::HaasAsr,
    words: String,
    alpha: f32,
}

impl desk_companion_proto::audio::SpeechRecognizer for AlwaysKeywords {
    fn recognize(
        &mut self,
        buf: &AudioBuffer,
    ) -> Result<String, desk_companion_proto::audio::AudioError> {
        let f: Vec<f32> = buf.samples().iter().map(|&s| s as f32 / 32768.0).collect();
        match self.h.transcribe_f32_kw(
            &f,
            buf.sample_rate(),
            false,
            Some((&self.words, self.alpha)),
        ) {
            Ok(t) if !t.text.trim().is_empty() => Ok(t.text),
            _ => Err(desk_companion_proto::audio::AudioError::NotRecognized),
        }
    }
}

/// 測る用の聞き取りを用意する（`EvalRec::Retry` / `All`。Haas が要る）
fn spawn_eval_rec(
    mode: &EvalRec,
    lib: PathBuf,
    model: PathBuf,
    keywords: (String, desk_companion_app::wake::WakeCfg),
    log: &mut Logger,
) -> RecWorker {
    let note = std::sync::Arc::new(std::sync::Mutex::new(
        None::<desk_companion_haas::RetryNote>,
    ));
    let (words, cfg) = keywords;
    let mode2 = mode.clone();
    let note2 = note.clone();
    let mut rec = RecWorker::spawn("Haas-ja-v1.0（asr-eval の測る用）", move || {
        let mut h = desk_companion_haas::HaasAsr::load(&lib, &model, None).map_err(|e| e.0)?;
        Ok(match mode2 {
            EvalRec::All(alpha) => Box::new(AlwaysKeywords { h, words, alpha })
                as Box<dyn desk_companion_proto::audio::SpeechRecognizer>,
            EvalRec::Retry(alpha) => {
                h.retry = Some(keyword_retry(words, cfg, alpha, note2));
                Box::new(h)
            }
            EvalRec::Live | EvalRec::Off => Box::new(h),
        })
    });
    if matches!(mode, EvalRec::Retry(_)) {
        rec.retry_note = Some(note);
    }
    match rec.wait_ready() {
        Ok(ms) => log.line(format!("聞き取りの用意: {ms} ms（{}）", rec.name)),
        Err(e) => exit(log, format!("聞き取りを用意できない: {e}")),
    }
    rec
}

/// 本物の録る口: 既定の入力を live と同じ開き方（`LiveMic::open_default`）で、最初の録音のときに開く
struct MicRecorder {
    mic: Option<LiveMic>,
}

impl Recorder for MicRecorder {
    fn start(&mut self) -> Result<(), String> {
        if self.mic.is_none() {
            let m = LiveMic::open_default(EndpointConfig::default())?;
            println!("  マイク: {}", m.describe);
            self.mic = Some(m);
        }
        let m = self.mic.as_mut().ok_or("マイクが無い")?;
        // 止めている間の分は捨ててから録り始める
        m.set_muted(true);
        m.set_muted(false);
        Ok(())
    }
    fn take(&mut self) -> Vec<i16> {
        self.mic.as_mut().map(|m| m.take_raw()).unwrap_or_default()
    }
    fn stop(&mut self) {
        if let Some(m) = self.mic.as_mut() {
            m.set_muted(true);
        }
    }
    fn rate(&self) -> u32 {
        self.mic.as_ref().map_or(asr_eval::RATE, |m| m.rate)
    }
}

/// live と同じ聞き取り（`make_rec`）。時間切れのあとは、遅れて来た結果を捨ててから次へ
struct RecTranscribe {
    rec: RecWorker,
    stuck: bool,
}

impl RecTranscribe {
    fn wait(&self, limit: Duration) -> Option<(Result<String, ()>, u128)> {
        let t = Instant::now();
        while t.elapsed() < limit {
            if let Some(RecEvent::Heard(r, ms)) = self.rec.try_event() {
                return Some((r.map_err(|_| ()), ms));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }
}

impl Transcribe for RecTranscribe {
    fn retry_note(&mut self) -> Option<RetryInfo> {
        self.rec.take_retry_note().map(|n| match n {
            desk_companion_haas::RetryNote::Used { first } => RetryInfo::Used { first },
            desk_companion_haas::RetryNote::Unused { retried } => RetryInfo::Unused { retried },
        })
    }
    fn transcribe(&mut self, audio: AudioBuffer) -> (Heard, u128) {
        if self.stuck {
            return (Heard::TimedOut, 0);
        }
        self.rec.submit(audio);
        match self.wait(TRANSCRIBE_LIMIT) {
            Some((Ok(t), ms)) => (Heard::Text(t), ms),
            Some((Err(()), ms)) => (Heard::NotRecognized, ms),
            None => {
                // 遅れて来る結果が次の文に混ざらないよう待って捨てる。来なければ残りは時間切れ
                self.stuck = self.wait(TRANSCRIBE_LIMIT * 2).is_none();
                (Heard::TimedOut, TRANSCRIBE_LIMIT.as_millis())
            }
        }
    }
}

fn exit(log: &mut Logger, msg: String) -> ! {
    log.line(msg);
    std::process::exit(2)
}

/// 採点だけ（マイクは開かない）
fn score(
    dir: &Path,
    haas: Option<(PathBuf, PathBuf)>,
    scripted: Option<String>,
    keywords: Option<(String, desk_companion_app::wake::WakeCfg)>,
    o: &AsrOpt,
    log: &mut Logger,
) {
    let (rep, how) = match o.hyps.as_deref() {
        // 外の文で採点するときは、録った置き場の score.txt を上書きしないよう --score-out を必ず使う
        Some(_) if o.score_out.is_none() => {
            exit(log, "--score-from-jsonl には --score-out DIR が要る".into())
        }
        Some(h) => score_hyps(dir, h, log),
        None => score_rec(dir, haas, scripted, keywords, o, log),
    };
    print!("{}", rep.render());
    write_out(dir, &rep, &how, o, log);
}

/// r162 の追い 3: 別に動かした聞き取り（whisper.cpp など）の文で採点だけ。聞き取りはしない・WAV も読まない
fn score_hyps(dir: &Path, h: &Path, log: &mut Logger) -> (asr_eval::Report, String) {
    let t = std::fs::read_to_string(h)
        .unwrap_or_else(|e| exit(log, format!("{} を読めない: {e}", h.display())));
    let (hyps, bad) = asr_eval::read_hyps(&t);
    log.line(format!(
        "採点（r162 の追い 3）: {} を {} の文（{} 行・読めない行 {bad}）で。聞き取りはしない",
        dir.display(),
        h.display(),
        hyps.len()
    ));
    let rep = asr_eval::score_from_hyps(dir, &hyps)
        .unwrap_or_else(|e| exit(log, format!("採点できない: {e}")));
    let how = format!("別に動かした聞き取りの文: {}", h.display());
    (rep, how)
}

/// live と同じ聞き取り（または測る用の形）で聞いて採点する
fn score_rec(
    dir: &Path,
    haas: Option<(PathBuf, PathBuf)>,
    scripted: Option<String>,
    keywords: Option<(String, desk_companion_app::wake::WakeCfg)>,
    o: &AsrOpt,
    log: &mut Logger,
) -> (asr_eval::Report, String) {
    if haas.is_none() && scripted.is_none() {
        exit(log, "採点には --haas LIBSPEECH GGUF が要る".into());
    }
    let (entries, _) =
        asr_eval::read_manifest(dir).unwrap_or_else(|e| exit(log, format!("採点できない: {e}")));
    log.line(format!(
        "採点（r162）: {}（{} 行）。live と同じ聞き取り・聞き直しで聞く。マイクは開かない",
        dir.display(),
        entries.len()
    ));
    let keywords = keywords.map(|(w, c)| (keyword_lines(&w), c));
    let mode = eval_rec(&o.kw);
    let words = keywords.as_ref().map(|k| k.0.replace('\n', "|"));
    let how = match (&mode, &words) {
        (EvalRec::Off, _) | (_, None) => "寄せない（聞き直しもしない）".to_string(),
        (EvalRec::Live, Some(w)) => format!("live と同じ聞き直し「{w}」強さ {HAAS_KEYWORDS_ALPHA}"),
        (EvalRec::Retry(a), Some(w)) => format!("live と同じ聞き直し「{w}」強さ {a}（測る用）"),
        (EvalRec::All(a), Some(w)) => {
            format!("どの文も最初から「{w}」に寄せて 1 度聞く・強さ {a}（測る用。live には無い）")
        }
    };
    log.line(format!("聞き取りの形: {how}"));
    let rec = match (&mode, haas, keywords) {
        (EvalRec::Off, haas, _) => make_rec(haas, scripted, None, None, log),
        (EvalRec::Retry(_) | EvalRec::All(_), Some((lib, model)), Some(k)) => {
            spawn_eval_rec(&mode, lib, model, k, log)
        }
        (_, haas, keywords) => make_rec(haas, scripted, keywords, None, log),
    };
    let mut tr = RecTranscribe { rec, stuck: false };
    let rep =
        score_session(dir, &mut tr).unwrap_or_else(|e| exit(log, format!("採点できない: {e}")));
    (rep, how)
}

fn write_out(dir: &Path, rep: &asr_eval::Report, how: &str, o: &AsrOpt, log: &mut Logger) {
    let out = match o.score_out.as_deref() {
        Some(p) => {
            if let Err(e) = asr_eval::private_dir(p) {
                exit(log, format!("置き場を作れない {}: {e}", p.display()));
            }
            if let Err(e) =
                asr_eval::write_private(&p.join("config.txt"), format!("{how}\n").as_bytes())
            {
                exit(log, format!("結果を書けない: {e}"));
            }
            p
        }
        None => dir,
    };
    match write_report(out, rep) {
        Ok((a, b)) => log.line(format!(
            "結果を書いた（0600）: {} ・ {}",
            a.display(),
            b.display()
        )),
        Err(e) => exit(log, format!("結果を書けない: {e}")),
    }
}

pub fn asr_eval(
    o: AsrOpt,
    haas: Option<(PathBuf, PathBuf)>,
    scripted: Option<String>,
    keywords: Option<(String, desk_companion_app::wake::WakeCfg)>,
    log: &mut Logger,
) {
    if let Some(dir) = o.score_only.as_deref() {
        if o.prompts.is_some() {
            // 採点は manifest.jsonl の正しい文（ref）で数える。台本のファイルは録るときだけ
            exit(
                log,
                "--prompts は録るときだけ（--score-only は manifest.jsonl の文で採点する）".into(),
            );
        }
        return score(dir, haas, scripted, keywords, &o, log);
    }
    if o.hyps.is_some() {
        exit(log, "--score-from-jsonl は --score-only DIR と使う".into());
    }
    // r164: 台本のファイルは、端末かどうかを見る前・置き場を作る前・マイクを開く前に読む（無い・空ならここで終わる）
    let items = match o.prompts.as_deref() {
        Some(_) if o.freeform => exit(log, "--prompts と --freeform はいっしょに使えない".into()),
        Some(p) => Some(asr_eval::load_prompts(p).unwrap_or_else(|e| exit(log, e))),
        None => None,
    };
    // 録音は、オーナーが端末から動かしたときだけ（自動では始めない）
    if !std::io::stdin().is_terminal() {
        exit(
            log,
            "録音は端末（ターミナル.app）から手で動かしたときだけ。マイクは開かない（採点だけなら --score-only DIR）"
                .into(),
        );
    }
    let root = match o.out.clone() {
        Some(p) => {
            if let Some(g) = inside_git(&p) {
                log.line(format!(
                    "注意: --out {} は git の作業木（{}）の中。録音をコミットしないこと",
                    p.display(),
                    g.display()
                ));
            }
            p
        }
        None => default_root(|k| std::env::var(k).ok()).unwrap_or_else(|e| exit(log, e)),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let off = desk_companion_app::notice::local_offset_s().unwrap_or(0);
    let dir = new_session_dir(&root, &session_name(now, off))
        .unwrap_or_else(|e| exit(log, format!("置き場を作れない {}: {e}", root.display())));
    let mut cfg = SessionCfg {
        freeform: o.freeform,
        ..SessionCfg::default()
    };
    if let Some(items) = items {
        cfg.items = items;
    }
    println!(
        "読み上げの録音（r162）。置き場: {}（0700、ファイルは 0600。送らない）",
        dir.display()
    );
    if o.freeform {
        println!("自由に話す形（--freeform）: Enter で録り始め、Enter で止め、言いたかった文を打つ。q で終わる");
    } else {
        if let Some(p) = o.prompts.as_deref() {
            println!("台本のファイル（r164）: {}", p.display());
        }
        println!(
            "台本 {} 文。文が出たら Enter で録り始め、読み終えたら Enter。Enter で残す・r で録り直す・s で飛ばす。q で終わる（そこまでは残る）",
            cfg.items.len()
        );
    }
    println!("初めてのときは macOS がターミナルのマイクの許可を聞くので、「許可」を押してください");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for l in std::io::stdin().lock().lines() {
            let Ok(l) = l else { break };
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    let mut mic = MicRecorder { mic: None };
    let mut out = std::io::stdout();
    let sum = record_session(&dir, &cfg, &mut mic, &rx, &mut out)
        .unwrap_or_else(|e| exit(log, format!("録音を続けられない: {e}")));
    let _ = out.flush();
    let peak = mic.mic.as_ref().map(|m| (m.received, m.peak));
    drop(mic);
    if let Some((n, 0)) = peak.filter(|(n, _)| *n > 0) {
        log.line(format!("マイクの標本 {n} がすべて 0（マイクの許可が無いときの形）。システム設定 → プライバシーとセキュリティ → マイク で、ターミナルを許可してください"));
    }
    if sum.kept == 0 {
        log.line(format!(
            "残した文が無いので採点しない（置き場 {}）",
            dir.display()
        ));
        return;
    }
    if haas.is_none() && scripted.is_none() {
        log.line(format!(
            "採点するときは: companion asr-eval --score-only {} --haas LIBSPEECH GGUF",
            dir.display()
        ));
        return;
    }
    score(&dir, haas, scripted, keywords, &o, log);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 既定（何も付けない）は live と同じ聞き直し。どの文も寄せるのは `--asr-keywords-all` のときだけ
    #[test]
    fn default_path_is_live_retry_only() {
        assert_eq!(eval_rec(&AsrKeywords::default()), EvalRec::Live);
        let k = |all, alpha, off| AsrKeywords { all, alpha, off };
        assert_eq!(eval_rec(&k(false, Some(1.5), false)), EvalRec::Retry(1.5));
        assert_eq!(
            eval_rec(&k(true, None, false)),
            EvalRec::All(HAAS_KEYWORDS_ALPHA)
        );
        assert_eq!(eval_rec(&k(true, Some(2.0), false)), EvalRec::All(2.0));
        // 寄せないが勝つ
        assert_eq!(eval_rec(&k(true, Some(2.0), true)), EvalRec::Off);
        assert_eq!(HAAS_KEYWORDS_ALPHA, 1.0, "live の強さは変えない");
    }

    /// Haas の keywords は 1 行に 1 つ。asr-eval では「|」で区切る（「ルナ」だけなら live と同じ字のまま）
    #[test]
    fn keyword_lines_split_on_bar() {
        assert_eq!(keyword_lines("ルナ"), "ルナ");
        assert_eq!(
            keyword_lines("ルナ| コハク ||ポモドーロ|"),
            "ルナ\nコハク\nポモドーロ"
        );
        assert_eq!(keyword_lines(""), "");
    }
}
