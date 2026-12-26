//! r166: 夜間の無音時間に Irodori を下ろし、shiori-bert でその日の会話を話題ごとに区切って書き、
//! 朝までに Irodori を戻す（既定オフ）。失敗・時間切れでも声の子は必ず戻す。
//! 記録には件数だけを出し、会話の本文は出さない。

use crate::ext::QuietSpan;
use crate::memory::{date_of, day_number, Memory, Summarizer, MEMORY_CHARS};
use crate::run::Logger;
use crate::voice::VoiceSource;
use desk_companion_shiori::{memory_is_tight, utterances_from_turns, ShioriSegmenter, TopicSegmenter, TopicSpan};
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

type SummarizeFn = Arc<dyn Fn(usize) -> Result<String, String> + Send + Sync>;
type SaveTopicsFn = Arc<dyn Fn(&str, &str) -> Result<(), String> + Send + Sync>;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const DEFAULT_MARGIN_MIN: u32 = 90;
pub const DEFAULT_TIMEOUT_MIN: u32 = 20;
pub const DEFAULT_START_DELAY_MIN: u32 = 5;
pub const DEFAULT_MIN_FREE_PCT: u32 = 10;
/// 0 なら MB では見ない（割合だけで決める）。
pub const DEFAULT_MIN_FREE_MB: u64 = 0;
const DAY_MIN: u32 = 24 * 60;

#[derive(Clone)]
pub struct ShioriCfg {
    pub model_dir: PathBuf,
    pub unidic_dir: PathBuf,
    pub margin_min: u32,
    pub timeout_min: u32,
    pub start_delay_min: u32,
    pub min_free_pct: u32,
    pub min_free_mb: u64,
    pub offset_s: i64,
    /// 入れ替えを行う時間（`--shiori-window`）。無ければ無音の時間（`--ext-quiet`）と同じ。
    /// 付けるときは無音の時間の内側でなければならない。
    pub window: Option<QuietSpan>,
}

impl Default for ShioriCfg {
    fn default() -> Self {
        Self {
            model_dir: PathBuf::new(),
            unidic_dir: PathBuf::new(),
            margin_min: DEFAULT_MARGIN_MIN,
            timeout_min: DEFAULT_TIMEOUT_MIN,
            start_delay_min: DEFAULT_START_DELAY_MIN,
            min_free_pct: DEFAULT_MIN_FREE_PCT,
            min_free_mb: DEFAULT_MIN_FREE_MB,
            offset_s: 0,
            window: None,
        }
    }
}

/// 試験用の差し込み（本番は `Engine::Real`）。
#[derive(Clone)]
pub enum Engine {
    Real,
    Test(TestEngine),
}

#[derive(Clone)]
pub struct TestEngine {
    /// 発話数を受け取り、話題の範囲を返す（本文は見ない）。
    pub segment: Arc<dyn Fn(usize) -> Result<Vec<TopicSpan>, String> + Send + Sync>,
    pub free_pct: Option<u32>,
    pub free_mb: Option<u64>,
    /// 試験: 処理をこの時間だけ止めて時間切れを起こす。
    pub hang: Duration,
    pub summarize: Option<SummarizeFn>,
}

enum JobMsg {
    Done {
        date: String,
        turns: usize,
        sentences: usize,
        topics: usize,
        ms: u128,
    },
    Failed {
        date: String,
        why: String,
    },
}

enum State {
    Idle,
    Running {
        date: String,
        started: Instant,
        rx: Receiver<JobMsg>,
        handle: Option<JoinHandle<()>>,
        stop: Arc<AtomicBool>,
    },
    Restoring {
        date: String,
        _since: Instant,
        tries: u32,
        outcome: String,
    },
    Done {
        date: String,
    },
}

pub struct ShioriNight {
    pub cfg: ShioriCfg,
    engine: Engine,
    state: State,
    missing_logged: bool,
}

impl ShioriNight {
    pub fn new(cfg: ShioriCfg) -> Self {
        Self {
            cfg,
            engine: Engine::Real,
            state: State::Idle,
            missing_logged: false,
        }
    }

    pub fn with_test(cfg: ShioriCfg, engine: TestEngine) -> Self {
        Self {
            cfg,
            engine: Engine::Test(engine),
            state: State::Idle,
            missing_logged: false,
        }
    }

    /// 毎回の待ちループから呼ぶ。`quiet` と `memory` が無ければ載せない。
    pub fn tick(
        &mut self,
        now: i64,
        quiet: Option<&QuietSpan>,
        memory: Option<&Memory>,
        voice: &mut dyn VoiceSource,
        busy: bool,
        log: &mut Logger,
    ) {
        let Some(q) = quiet else {
            self.skip_prereq("夜間の無音（--ext-quiet）が無いので、話題の区切りは見送る", voice, log);
            return;
        };
        let Some(mem) = memory else {
            self.skip_prereq("記憶の置き場（--memory-dir）が無いので、話題の区切りは見送る", voice, log);
            return;
        };
        if self.cfg.model_dir.as_os_str().is_empty() && matches!(self.engine, Engine::Real) {
            self.skip_prereq("shiori の重み（--shiori-model）が無いので、話題の区切りは見送る", voice, log);
            return;
        }
        if self.cfg.unidic_dir.as_os_str().is_empty() && matches!(self.engine, Engine::Real) {
            self.skip_prereq("shiori の辞書（--shiori-unidic）が無いので、話題の区切りは見送る", voice, log);
            return;
        }

        if let Some(w) = self.cfg.window.as_ref() {
            if !window_inside_quiet(w, q) {
                self.skip_prereq(
                    "入れ替えの時間（--shiori-window）が無音の時間（--ext-quiet）の外なので、話題の区切りは見送る",
                    voice,
                    log,
                );
                return;
            }
        }
        let work = self.cfg.window.as_ref().unwrap_or(q);
        let min = min_of_day(now, self.cfg.offset_s);
        // 会話の日付は無音の時間で決める（日付をまたぐ夜は、無音が始まった日）
        let date = conversation_date(now, self.cfg.offset_s, q);
        let timeout = match &self.state {
            State::Running { started, .. } => {
                started.elapsed() >= Duration::from_secs(self.cfg.timeout_min as u64 * 60)
            }
            _ => false,
        };
        let must_restore = timeout
            || past_deadline(min, work, self.cfg.margin_min)
            || !work.contains(min);

        if matches!(self.state, State::Running { .. }) {
            self.poll_running(must_restore, timeout, work.contains(min), voice, log);
            return;
        }
        if matches!(self.state, State::Restoring { .. }) {
            self.pump_restore(voice, log);
            return;
        }
        if let State::Done { date: done } = &self.state {
            if done != &date
                && work.contains(min)
                && in_work_window(min, work, self.cfg.start_delay_min, self.cfg.margin_min)
            {
                self.state = State::Idle;
            } else {
                return;
            }
        }
        if matches!(self.state, State::Idle)
            && work.contains(min)
            && in_work_window(min, work, self.cfg.start_delay_min, self.cfg.margin_min)
        {
            self.maybe_start(now, q, mem, voice, busy, log, date);
        }
    }

    fn poll_running(
        &mut self,
        must_restore: bool,
        timeout: bool,
        in_quiet: bool,
        voice: &mut dyn VoiceSource,
        log: &mut Logger,
    ) {
        let State::Running { date: d, rx, handle, stop, .. } = &mut self.state else {
            return;
        };
        match rx.try_recv() {
            Ok(JobMsg::Done {
                date,
                turns,
                sentences,
                topics,
                ms,
            }) => {
                log.line(format!(
                    "夜間の話題の区切りが終わった（{date}、やり取り {turns}、文 {sentences}、話題 {topics}、{ms} ms）"
                ));
                let _ = handle.take();
                self.enter_restore(date, voice, log, "終わった");
            }
            Ok(JobMsg::Failed { date, why }) => {
                log.line(format!(
                    "夜間の話題の区切りを見送った（{date}、{why}）。声の子を戻す"
                ));
                let _ = handle.take();
                self.enter_restore(date, voice, log, &format!("見送り（{why}）"));
            }
            Err(TryRecvError::Empty) if must_restore => {
                stop.store(true, Ordering::SeqCst);
                let why = if timeout {
                    "時間切れ"
                } else if !in_quiet {
                    "入れ替えの時間の外"
                } else {
                    "朝までの余裕"
                };
                log.line(format!("夜間の話題の区切りを止める（{d}、{why}）。声の子を戻す"));
                if let Some(h) = handle.take() {
                    let _ = h.join();
                }
                let date = d.clone();
                self.enter_restore(date, voice, log, why);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                stop.store(true, Ordering::SeqCst);
                if let Some(h) = handle.take() {
                    let _ = h.join();
                }
                let date = d.clone();
                log.line("夜間の話題の区切りの処理が切れたので、声の子を戻す".into());
                self.enter_restore(date, voice, log, "処理が切れた");
            }
        }
    }

    fn skip_prereq(&mut self, msg: &str, voice: &mut dyn VoiceSource, log: &mut Logger) {
        if voice.is_parked() {
            // 条件が足りなくても、止まっていれば戻す
            match voice.resume() {
                Ok(()) => log.line("夜間の作業の条件が足りないので、声の子を戻した".into()),
                Err(e) => log.line(format!("声の子を戻せない（また試す）: {e}")),
            }
        }
        if !self.missing_logged {
            log.line(msg.into());
            self.missing_logged = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn maybe_start(
        &mut self,
        _now: i64,
        _q: &QuietSpan,
        mem: &Memory,
        voice: &mut dyn VoiceSource,
        busy: bool,
        log: &mut Logger,
        date: String,
    ) {
        if matches!(self.state, State::Running { .. } | State::Restoring { .. }) {
            return;
        }
        if mem.has_topics(&date) {
            if let State::Idle = self.state {
                log.line(format!("夜間の話題の区切りは既にある（{date}）ので、声の子は止めない"));
                self.state = State::Done { date };
            }
            return;
        }
        if busy {
            return;
        }
        if voice.is_parked() {
            // 途中で落ちて止まっているだけ、かも。処理から始める。
        } else if let Err(e) = voice.park() {
            log.line(format!("声の子を止められないので、今夜の区切りは見送る: {e}"));
            return;
        } else {
            log.line(format!("夜間の話題の区切りを始める（{date}）。声の子を止めた"));
        }

        self.wait_for_memory_settle(voice);
        if self.tight_memory() {
            log.line("空きメモリが足りないので今夜の区切りは見送り、声の子を戻す".into());
            self.enter_restore(date, voice, log, "空きメモリが足りない");
            return;
        }

        let (rx, handle, stop) = self.spawn_job(date.clone(), mem);
        self.state = State::Running {
            date,
            started: Instant::now(),
            rx,
            handle: Some(handle),
            stop,
        };
    }

    fn tight_memory(&self) -> bool {
        match &self.engine {
            Engine::Real => memory_is_tight(self.cfg.min_free_pct, self.cfg.min_free_mb),
            Engine::Test(t) => {
                t.free_pct.is_some_and(|p| p < self.cfg.min_free_pct)
                    || (self.cfg.min_free_mb > 0
                        && t.free_mb.is_some_and(|m| m < self.cfg.min_free_mb))
            }
        }
    }

    /// 声の子が落ちて空きが戻るのを待つ（試験では待たない）。最大約 10 秒 + 短い落ち着き。
    fn wait_for_memory_settle(&self, voice: &dyn VoiceSource) {
        if matches!(self.engine, Engine::Test(_)) {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if voice.park_settled() {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }
        thread::sleep(Duration::from_secs(2));
    }

    fn spawn_job(&self, date: String, mem: &Memory) -> (Receiver<JobMsg>, JoinHandle<()>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let engine = self.engine.clone();
        let cfg = self.cfg.clone();
        let turns = mem.read_turns_on(&date).unwrap_or_default();
        let summarizer = mem.summarizer();
        let date_t = date.clone();
        // Memory の書き込みはスレッドから直接呼ばず、結果の JSON をこちらで書く…
        // ただし終わってから書くと、時間切れで落ちたときに何も残らない。スレッド内で書く。
        let mem_writer = TopicsWriter::from_memory(mem);
        let handle = thread::spawn(move || {
            let t0 = Instant::now();
            let result = run_job(
                &date_t,
                &turns,
                &engine,
                &cfg,
                summarizer,
                &mem_writer,
                &stop_t,
            );
            let ms = t0.elapsed().as_millis();
            let msg = match result {
                Ok((sentences, topics)) => JobMsg::Done {
                    date: date_t,
                    turns: turns.len(),
                    sentences,
                    topics,
                    ms,
                },
                Err(why) => JobMsg::Failed { date: date_t, why },
            };
            let _ = tx.send(msg);
        });
        (rx, handle, stop)
    }

    fn enter_restore(&mut self, date: String, voice: &mut dyn VoiceSource, log: &mut Logger, outcome: &str) {
        self.state = State::Restoring {
            date,
            _since: Instant::now(),
            tries: 0,
            outcome: outcome.to_string(),
        };
        self.pump_restore(voice, log);
    }

    fn pump_restore(&mut self, voice: &mut dyn VoiceSource, log: &mut Logger) {
        let State::Restoring { date, tries, outcome, .. } = &mut self.state else {
            return;
        };
        *tries += 1;
        match voice.resume() {
            Ok(()) => {
                log.line(format!("声の子を戻した（{date}、{outcome}）"));
                self.state = State::Done { date: date.clone() };
            }
            Err(e) => {
                log.line(format!("声の子を戻せない（{tries} 回目、また試す）: {e}"));
                // 状態は Restoring のまま
            }
        }
    }
}

fn run_job(
    date: &str,
    turns: &[(String, String)],
    engine: &Engine,
    cfg: &ShioriCfg,
    summarizer: Option<Summarizer>,
    writer: &TopicsWriter,
    stop: &AtomicBool,
) -> Result<(usize, usize), String> {
    if stop.load(Ordering::SeqCst) {
        return Err("止めた".into());
    }
    if let Engine::Test(t) = engine {
        if !t.hang.is_zero() {
            let end = Instant::now() + t.hang;
            while Instant::now() < end {
                if stop.load(Ordering::SeqCst) {
                    return Err("止めた".into());
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        if t.free_pct.is_some_and(|p| p < cfg.min_free_pct)
            || (cfg.min_free_mb > 0 && t.free_mb.is_some_and(|m| m < cfg.min_free_mb))
        {
            return Err("空きメモリが足りない".into());
        }
    } else if memory_is_tight(cfg.min_free_pct, cfg.min_free_mb) {
        return Err("空きメモリが足りない".into());
    }

    let utt = utterances_from_turns(turns);
    let sentences = utt.len();
    if stop.load(Ordering::SeqCst) {
        return Err("止めた".into());
    }
    let spans = match engine {
        Engine::Test(t) => (t.segment)(sentences)?,
        Engine::Real => {
            let mut seg = ShioriSegmenter::load(&cfg.model_dir, &cfg.unidic_dir)?;
            if stop.load(Ordering::SeqCst) {
                drop(seg);
                return Err("止めた".into());
            }
            let s = seg.segment(&utt)?;
            drop(seg);
            s
        }
    };
    let topics = if spans.is_empty() {
        if sentences == 0 {
            Vec::new()
        } else {
            vec![TopicSpan {
                start: 0,
                end: sentences,
                n_sentences: sentences,
                piece_breaks: 0,
            }]
        }
    } else {
        spans
    };

    let mut out_topics = Vec::new();
    for (i, sp) in topics.iter().enumerate() {
        if stop.load(Ordering::SeqCst) {
            return Err("止めた".into());
        }
        let slice = if sp.start < utt.len() {
            &utt[sp.start..sp.end.min(utt.len())]
        } else {
            &[][..]
        };
        let summary = match engine {
            Engine::Test(t) => {
                if let Some(f) = &t.summarize {
                    f(slice.len()).unwrap_or_default()
                } else {
                    String::new()
                }
            }
            Engine::Real => summarize_topic(summarizer.as_ref(), slice, stop),
        };
        let chars = summary.chars().count();
        out_topics.push(json!({
            "id": i + 1,
            "sentences": sp.n_sentences,
            "piece_breaks": sp.piece_breaks,
            "summary": summary,
            "summary_chars": chars,
        }));
    }
    let body = json!({
        "date": date,
        "version": 1,
        "turns": turns.len(),
        "sentences": sentences,
        "topics": out_topics,
    });
    writer.save(date, &body.to_string())?;
    Ok((sentences, topics.len()))
}

fn summarize_topic(summarizer: Option<&Summarizer>, slice: &[(String, String)], stop: &AtomicBool) -> String {
    let Some(s) = summarizer else {
        return String::new();
    };
    if slice.is_empty() {
        return String::new();
    }
    let mut input = String::new();
    for (spk, text) in slice {
        use std::fmt::Write;
        let _ = writeln!(&mut input, "{spk}：{text}");
        if input.chars().count() > 2000 {
            break;
        }
    }
    let prompt = format!(
        "次の会話のまとまりを、{MEMORY_CHARS}字以内の日本語で要約してください。住所・番号・秘密は書かないでください。"
    );
    match s(&prompt, &input, stop) {
        Ok(t) => t.chars().take(MEMORY_CHARS).collect(),
        Err(_) => String::new(),
    }
}

/// 記憶への書き口（スレッドへ渡す）。本文は JSON の要約欄だけ。
#[derive(Clone)]
pub struct TopicsWriter {
    inner: SaveTopicsFn,
}

impl TopicsWriter {
    pub fn save(&self, date: &str, json: &str) -> Result<(), String> {
        (self.inner)(date, json)
    }

    pub fn from_memory(mem: &Memory) -> Self {
        let store = mem.store().clone_handle();
        Self {
            inner: Arc::new(move |date, body| store.save_topics(date, body)),
        }
    }
}

pub fn min_of_day(unix: i64, offset_s: i64) -> u32 {
    let s = (unix + offset_s).rem_euclid(86_400);
    (s / 60) as u32
}

pub fn conversation_date(unix: i64, offset_s: i64, quiet: &QuietSpan) -> String {
    let date = date_of(unix, offset_s);
    let min = min_of_day(unix, offset_s);
    if quiet.start_min > quiet.end_min && min < quiet.end_min {
        if let Some(n) = day_number(&date) {
            return date_of((n - 1) * 86_400, 0);
        }
    }
    date
}

pub fn deadline_min(quiet: &QuietSpan, margin: u32) -> u32 {
    if quiet.end_min >= margin {
        quiet.end_min - margin
    } else {
        quiet.end_min + DAY_MIN - margin
    }
}

pub fn past_deadline(now_min: u32, quiet: &QuietSpan, margin: u32) -> bool {
    if !quiet.contains(now_min) {
        return false;
    }
    let d = deadline_min(quiet, margin);
    if quiet.start_min > quiet.end_min {
        now_min >= d && now_min < quiet.end_min
    } else {
        now_min >= d
    }
}

pub fn in_work_window(now_min: u32, quiet: &QuietSpan, delay: u32, margin: u32) -> bool {
    if !quiet.contains(now_min) || past_deadline(now_min, quiet, margin) {
        return false;
    }
    let since = if now_min >= quiet.start_min {
        now_min - quiet.start_min
    } else {
        now_min + DAY_MIN - quiet.start_min
    };
    since >= delay
}

/// 入れ替えの時間が、無音の時間の内側に収まるか（1 分単位）。
pub fn window_inside_quiet(window: &QuietSpan, quiet: &QuietSpan) -> bool {
    let mut any = false;
    for m in 0..DAY_MIN {
        if window.contains(m) {
            any = true;
            if !quiet.contains(m) {
                return false;
            }
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::VoiceChunk;
        struct FakeVoice {
        parked: bool,
        parks: u32,
        resumes: u32,
        fail_resumes: u32,
    }
    impl FakeVoice {
        fn new() -> Self {
            Self {
                parked: false,
                parks: 0,
                resumes: 0,
                fail_resumes: 0,
            }
        }
    }
    impl VoiceSource for FakeVoice {
        fn name(&self) -> String {
            "fake".into()
        }
        fn begin(&mut self, _text: &str) -> Result<(), String> {
            Ok(())
        }
        fn poll(&mut self) -> VoiceChunk {
            VoiceChunk::default()
        }
        fn park(&mut self) -> Result<(), String> {
            self.parked = true;
            self.parks += 1;
            Ok(())
        }
        fn resume(&mut self) -> Result<(), String> {
            if self.fail_resumes > 0 {
                self.fail_resumes -= 1;
                return Err("試験用の失敗".into());
            }
            self.parked = false;
            self.resumes += 1;
            Ok(())
        }
        fn is_parked(&self) -> bool {
            self.parked
        }
    }

    fn quiet() -> QuietSpan {
        QuietSpan::parse("23:00-07:00").unwrap()
    }

    fn unix(offset: i64, ymd: (i64, u32, u32), hm: (u32, u32)) -> i64 {
        let d = day_number(&format!("{:04}-{:02}-{:02}", ymd.0, ymd.1, ymd.2)).unwrap();
        d * 86_400 - offset + (hm.0 * 60 + hm.1) as i64 * 60
    }

    fn mem_tmp(name: &str) -> Memory {
        let d = std::env::temp_dir().join(format!("dc-shiori-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut notes = Vec::new();
        Memory::open(&d, None, 9 * 3600, Some("2026-11-16".into()), false, &mut notes).unwrap()
    }

    fn log_path(name: &str) -> (std::path::PathBuf, Logger) {
        let p = std::env::temp_dir().join(format!("dc-shiori-log-{}-{name}.txt", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let log = Logger::new(Some(&p), Instant::now());
        (p, log)
    }

    fn read_log(p: &std::path::Path) -> String {
        std::fs::read_to_string(p).unwrap_or_default()
    }

    fn test_engine() -> TestEngine {
        TestEngine {
            segment: Arc::new(|n| {
                if n <= 1 {
                    Ok(vec![TopicSpan {
                        start: 0,
                        end: n,
                        n_sentences: n,
                        piece_breaks: 0,
                    }])
                } else {
                    Ok(vec![
                        TopicSpan {
                            start: 0,
                            end: n / 2,
                            n_sentences: n / 2,
                            piece_breaks: 0,
                        },
                        TopicSpan {
                            start: n / 2,
                            end: n,
                            n_sentences: n - n / 2,
                            piece_breaks: 0,
                        },
                    ])
                }
            }),
            free_pct: Some(40),
            free_mb: Some(4000),
            hang: Duration::ZERO,
            summarize: Some(Arc::new(|n| Ok(format!("話題の要約（{n} 文）")))),
        }
    }

    const OFF: i64 = 9 * 3600;

    fn tick_until_done(n: &mut ShioriNight, t: i64, mem: &Memory, v: &mut FakeVoice, log: &mut Logger) {
        for _ in 0..200 {
            n.tick(t, Some(&quiet()), Some(mem), v, false, log);
            if matches!(n.state, State::Done { .. }) && !v.parked {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("終わらなかった");
    }

    #[test]
    fn work_window_and_date() {
        let q = quiet();
        assert!(!in_work_window(23 * 60 + 2, &q, 5, 90));
        assert!(in_work_window(23 * 60 + 5, &q, 5, 90));
        assert!(in_work_window(30, &q, 5, 90)); // 00:30
        assert!(!in_work_window(5 * 60 + 30, &q, 5, 90)); // 05:30 deadline
        assert!(past_deadline(5 * 60 + 30, &q, 90));
        assert!(!past_deadline(23 * 60 + 10, &q, 90));
        let t = unix(OFF, (2026, 11, 17), (0, 30));
        assert_eq!(conversation_date(t, OFF, &q), "2026-11-16");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        assert_eq!(conversation_date(t, OFF, &q), "2026-11-16");
    }

    #[test]
    fn shiori_window_must_lie_inside_quiet() {
        let q = quiet();
        let w = QuietSpan::parse("01:00-06:00").unwrap();
        assert!(window_inside_quiet(&w, &q));
        assert!(window_inside_quiet(&q, &q));
        assert!(!window_inside_quiet(&QuietSpan::parse("22:00-06:00").unwrap(), &q));
        assert!(!window_inside_quiet(&QuietSpan::parse("01:00-08:00").unwrap(), &q));
        // 01:00-06:00、余裕 30 分なら締め切りは 05:30
        assert!(!in_work_window(23 * 60 + 10, &w, 5, 30));
        assert!(!in_work_window(30, &w, 5, 30)); // 00:30 はまだ
        assert!(!in_work_window(60 + 2, &w, 5, 30)); // 01:02 は遅延待ち
        assert!(in_work_window(60 + 5, &w, 5, 30)); // 01:05
        assert!(!in_work_window(5 * 60 + 30, &w, 5, 30)); // 05:30
        assert!(past_deadline(5 * 60 + 30, &w, 30));
    }

    #[test]
    fn shiori_window_does_not_park_outside_or_when_outside_quiet() {
        let mem = mem_tmp("win");
        let mut v = FakeVoice::new();
        let (p, mut log) = log_path("win");
        let mut n = ShioriNight::with_test(
            ShioriCfg {
                offset_s: OFF,
                window: QuietSpan::parse("01:00-06:00"),
                margin_min: 30,
                ..Default::default()
            },
            test_engine(),
        );
        // 23:10（無音の中、入れ替えの時間の前）
        n.tick(
            unix(OFF, (2026, 11, 16), (23, 10)),
            Some(&quiet()),
            Some(&mem),
            &mut v,
            false,
            &mut log,
        );
        assert_eq!(v.parks, 0);
        // 01:10 なら始める
        tick_until_done(
            &mut n,
            unix(OFF, (2026, 11, 17), (1, 10)),
            &mem,
            &mut v,
            &mut log,
        );
        assert!(v.parks >= 1);
        assert!(!v.parked);
        assert!(mem.has_topics("2026-11-16"), "日付は無音が始まった日");
        let s = read_log(&p);
        assert!(!s.contains("今日の天気"), "{s}");

        // 窓が無音の外なら止めない
        let mut n2 = ShioriNight::with_test(
            ShioriCfg {
                offset_s: OFF,
                window: QuietSpan::parse("22:00-06:00"),
                ..Default::default()
            },
            test_engine(),
        );
        let mut v2 = FakeVoice::new();
        let (p2, mut log2) = log_path("winbad");
        n2.tick(
            unix(OFF, (2026, 11, 17), (1, 10)),
            Some(&quiet()),
            Some(&mem),
            &mut v2,
            false,
            &mut log2,
        );
        assert_eq!(v2.parks, 0);
        assert!(read_log(&p2).contains("--shiori-window"));
    }

    #[test]
    fn missing_quiet_does_not_park() {
        let mut n = ShioriNight::with_test(ShioriCfg { offset_s: OFF, ..Default::default() }, test_engine());
        let mem = mem_tmp("noquiet");
        let mut v = FakeVoice::new();
        let (p, mut log) = log_path("noquiet");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        n.tick(t, None, Some(&mem), &mut v, false, &mut log);
        assert_eq!(v.parks, 0);
        let s = read_log(&p);
        assert!(s.contains("--ext-quiet"), "{s}");
        assert!(!s.contains("合成"), "{s}");
    }

    #[test]
    fn missing_memory_does_not_park() {
        let mut n = ShioriNight::with_test(ShioriCfg { offset_s: OFF, ..Default::default() }, test_engine());
        let mut v = FakeVoice::new();
        let (p, mut log) = log_path("nomem");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        n.tick(t, Some(&quiet()), None, &mut v, false, &mut log);
        assert_eq!(v.parks, 0);
        assert!(read_log(&p).contains("--memory-dir"));
    }

    #[test]
    fn happy_path_writes_topics_and_restores() {
        let mem = mem_tmp("ok");
        // 合成のやり取り（試験ログには本文を出さない）
        mem.store()
            .append_turn("2026-11-16", "今日の天気はどう", "雨です")
            .unwrap();
        mem.store()
            .append_turn("2026-11-16", "そういえば映画見る", "いいね")
            .unwrap();
        let mut n = ShioriNight::with_test(
            ShioriCfg {
                offset_s: OFF,
                start_delay_min: 5,
                ..Default::default()
            },
            test_engine(),
        );
        let mut v = FakeVoice::new();
        let (p, mut log) = log_path("ok");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        tick_until_done(&mut n, t, &mem, &mut v, &mut log);
        assert!(v.parks >= 1);
        assert!(v.resumes >= 1);
        assert!(!v.parked);
        assert!(mem.has_topics("2026-11-16"));
        let body = mem.store().read_topics("2026-11-16").unwrap();
        assert!(body.contains("\"topics\""));
        assert!(body.contains("summary_chars"));
        // 生の会話文がログに出ない
        let s = read_log(&p);
        assert!(!s.contains("そういえば映画"), "{s}");
        assert!(!s.contains("今日の天気"), "{s}");
        assert!(s.contains("話題"), "{s}");
    }

    #[test]
    fn error_still_restores() {
        let mut eng = test_engine();
        eng.segment = Arc::new(|_| Err("試験の失敗".into()));
        let mem = mem_tmp("err");
        let mut n = ShioriNight::with_test(ShioriCfg { offset_s: OFF, ..Default::default() }, eng);
        let mut v = FakeVoice::new();
        let (p, mut log) = log_path("err");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        tick_until_done(&mut n, t, &mem, &mut v, &mut log);
        assert!(v.resumes >= 1);
        assert!(!v.parked);
        assert!(read_log(&p).contains("声の子を戻した"));
    }

    #[test]
    fn timeout_restores() {
        let mut eng = test_engine();
        eng.hang = Duration::from_secs(30);
        let mem = mem_tmp("to");
        let mut n = ShioriNight::with_test(
            ShioriCfg {
                offset_s: OFF,
                timeout_min: 0, // 0 分 = 直後に時間切れ（下で elapsed を見るので 1 回走らせてから）
                ..Default::default()
            },
            eng,
        );
        // timeout_min 0 は Duration::from_secs(0) ですぐ時間切れになる
        let mut v = FakeVoice::new();
        let (p, mut log) = log_path("to");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        n.tick(t, Some(&quiet()), Some(&mem), &mut v, false, &mut log);
        assert!(v.parked || v.parks >= 1);
        // 次の tick で時間切れ判定
        thread::sleep(Duration::from_millis(30));
        for _ in 0..50 {
            n.tick(t, Some(&quiet()), Some(&mem), &mut v, false, &mut log);
            if !v.parked && matches!(n.state, State::Done { .. }) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!v.parked, "時間切れでも戻す");
        let s = read_log(&p);
        assert!(s.contains("時間切れ") || s.contains("戻した"), "{s}");
    }

    #[test]
    fn already_done_does_not_park() {
        let mem = mem_tmp("done");
        mem.store()
            .save_topics("2026-11-16", "{\"date\":\"2026-11-16\",\"version\":1,\"turns\":0,\"sentences\":0,\"topics\":[]}")
            .unwrap();
        let mut n = ShioriNight::with_test(ShioriCfg { offset_s: OFF, ..Default::default() }, test_engine());
        let mut v = FakeVoice::new();
        let (p, mut log) = log_path("done");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        n.tick(t, Some(&quiet()), Some(&mem), &mut v, false, &mut log);
        assert_eq!(v.parks, 0);
        assert!(read_log(&p).contains("既にある"));
    }

    #[test]
    fn busy_or_before_delay_or_after_margin_skips() {
        let mem = mem_tmp("skip");
        let mut n = ShioriNight::with_test(ShioriCfg { offset_s: OFF, ..Default::default() }, test_engine());
        let mut v = FakeVoice::new();
        let (_p, mut log) = log_path("skip");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        n.tick(t, Some(&quiet()), Some(&mem), &mut v, true, &mut log);
        assert_eq!(v.parks, 0);
        let t2 = unix(OFF, (2026, 11, 16), (23, 2));
        n.tick(t2, Some(&quiet()), Some(&mem), &mut v, false, &mut log);
        assert_eq!(v.parks, 0);
        let t3 = unix(OFF, (2026, 11, 17), (5, 40));
        n.tick(t3, Some(&quiet()), Some(&mem), &mut v, false, &mut log);
        assert_eq!(v.parks, 0);
    }

    #[test]
    fn resume_is_retried() {
        let mem = mem_tmp("retry");
        let mut n = ShioriNight::with_test(ShioriCfg { offset_s: OFF, ..Default::default() }, test_engine());
        let mut v = FakeVoice::new();
        v.fail_resumes = 2;
        let (p, mut log) = log_path("retry");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        tick_until_done(&mut n, t, &mem, &mut v, &mut log);
        assert!(!v.parked);
        let s = read_log(&p);
        assert!(s.contains("また試す"), "{s}");
        assert!(s.contains("戻した"), "{s}");
    }

    #[test]
    fn tight_memory_does_not_keep_parked() {
        let mut eng = test_engine();
        eng.free_pct = Some(5);
        let mem = mem_tmp("mem");
        let mut n = ShioriNight::with_test(ShioriCfg { offset_s: OFF, ..Default::default() }, eng);
        let mut v = FakeVoice::new();
        let (p, mut log) = log_path("mem");
        let t = unix(OFF, (2026, 11, 16), (23, 10));
        tick_until_done(&mut n, t, &mem, &mut v, &mut log);
        assert!(!v.parked);
        assert!(read_log(&p).contains("空きメモリ"));
    }

    #[test]
    fn default_cfg_is_conservative() {
        let c = ShioriCfg::default();
        assert_eq!(c.margin_min, 90);
        assert_eq!(c.timeout_min, 20);
        assert_eq!(c.start_delay_min, 5);
        assert_eq!(c.min_free_pct, 10);
        assert_eq!(c.min_free_mb, 0);
        assert!(c.window.is_none());
    }

}
