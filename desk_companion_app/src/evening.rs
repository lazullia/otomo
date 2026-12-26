//! r155: 夜に 1 日 1 回だけ、その日の予定と会話と知らせの件数を短くふりかえるモジュール（`--evening-recap`、既定オフ）。
//!
//! 仕組み:
//! - 指定時刻（既定 21:30）以降、そのローカル日でまだ話していなければ生成・発話対象にする。
//! - 90 分以内に話せなかった場合、または `--ext-quiet` の無音帯に入った場合はその日は見送る。
//! - 予定の件名（最大 5 件・各 30 字）と会話履歴の新しい側（約 1500 字以内）、
//!   および通知・ポモドーロの件数だけから LLM 用の入力を作る。メールの本文や件名は扱わない。
//! - `--log-text` が無い限り、ログには件数と文字数・状態だけを書く。

use crate::ext::QuietSpan;
use crate::inbox::clean;
use crate::llm::{casual_tone, keep_japanese, shape_reply};
use crate::llm_stream::STREAM_STOPPED;
use crate::memory::{sanitize, Summarizer};
use crate::notice::{Clock, DAY_S};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};

/// r155: 既定の発話時刻（21:30 = 1290 分）。
pub const DEFAULT_AT_MIN: u32 = 21 * 60 + 30;
/// r155: 設定時刻から見送るまでの猶予（分）。
pub const GIVE_UP_AFTER_MIN: u32 = 90;
/// r155: 生成後テキストの最大文字数。
pub const MAX_CHARS: usize = 150;
/// r155: LLM 入力へ載せる予定の最大件数。
pub const MAX_AGENDA_ITEMS: usize = 5;
/// r155: LLM 入力へ載せる予定 1 件あたりの最大文字数。
pub const MAX_AGENDA_ITEM_CHARS: usize = 30;
/// r155: LLM 入力全体の最大文字数目安。
pub const MAX_INPUT_CHARS: usize = 1500;
/// r155: 会話ターン 1 件あたりの返答抜粋の最大文字数。
const MAX_REPLY_HEAD_CHARS: usize = 48;

/// r155: 夜のふりかえり用のシステムプロンプト。
pub const SYSTEM_PROMPT: &str = "\
あなたはデスクトップの相棒「ルナ」です。今日の1日をやさしく短くふりかえるひとことを作ってください。\
条件:\
- 日本語だけで 2〜3 文、全体で 120 文字以内にする。\
- 温かく親しみやすい口調で、最後はおやすみに近いねぎらいの言葉で結ぶ。\
- 箇条書き、見出し、記号の装飾（* や - や #）は使わない。\
- メールの件名や本文には触れず、必要なら件数だけに触れる。\
- 与えられた情報にない予定や話題は作り話にしない。";

/// r155: ふりかえりに使う件数まとめ（メールは件数のみ）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EveningCounts {
    pub cal_notices: usize,
    pub mail_notices: usize,
    pub pomodoro: usize,
}

impl EveningCounts {
    fn has_any(self) -> bool {
        self.cal_notices > 0 || self.mail_notices > 0 || self.pomodoro > 0
    }
}

/// r155: 今日の時刻と状態ファイル・無音帯を踏まえた実行可否の判定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DueVerdict {
    /// まだ時刻前、または今日は発話済み・見送り済み。
    NotNow,
    /// 発話できるタイミング。
    Due,
    /// 猶予超過または無音帯に入ったため今日は見送る（理由付き）。
    GiveUp(&'static str),
}

/// r155: 発話できる状態になった夜のふりかえり文。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadyRecap {
    pub text: String,
    pub used_llm: bool,
    pub agenda_count: usize,
    pub turn_count: usize,
    pub counts: EveningCounts,
}

/// r155: バックグラウンドでの LLM 生成を管理する状態。
pub enum JobPoll {
    /// まだ走っていない、またはまだ生成中。
    NoneOrRunning,
    /// 生成完了（失敗・タイムアウト時は決まり文句のフォールバック入り）。付随する記録行があれば返す。
    Ready(ReadyRecap, Option<String>),
    /// 発話開始などで中断されたため破棄した（ウィンドウ内ならあとで再試行可）。
    Aborted(&'static str),
}

struct RecapJob {
    rx: mpsc::Receiver<Result<String, String>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    agenda_count: usize,
    turn_count: usize,
    counts: EveningCounts,
    fallback: String,
}

/// r155: 1 日 1 回の「夜のふりかえり」状態と発話文生成。
pub struct EveningRecap {
    /// ローカル日の何分に話すか（例: 21:30 = 1290）。
    pub at_min: u32,
    /// `local_offset_s`（秒）。
    pub offset_s: i64,
    /// 現在時刻の取得元（テストでは偽の時刻を差し込める）。
    pub clock: Clock,
    /// 最終発話日を永続化する状態ファイル。
    pub state_path: Option<PathBuf>,
    last_day: Option<i64>,
    gave_up_day: Option<i64>,
    seen_day: Option<i64>,
    cal_count: usize,
    mail_count: usize,
    job: Option<RecapJob>,
    pending: Option<ReadyRecap>,
    /// 声で替えた時刻（その日 `YYYY-MM-DD` か `default`・分。`schedule` の置き場から渡す）
    overrides: Vec<(String, u32)>,
    life_note: Option<String>,
}

impl EveningRecap {
    /// r155: 設定値から初期状態を作る。`state_path` があれば保存済みの日付を読み込む。
    pub fn new(
        at_min: u32,
        offset_s: i64,
        clock: Clock,
        state_path: Option<PathBuf>,
    ) -> Self {
        let last_day = state_path.as_deref().and_then(read_day);
        Self {
            at_min,
            offset_s,
            clock,
            state_path,
            last_day,
            gave_up_day: None,
            seen_day: None,
            cal_count: 0,
            mail_count: 0,
            job: None,
            pending: None,
            overrides: Vec::new(),
            life_note: None,
        }
    }

    /// 声で替えた時刻を渡す（その日か `default`・分）
    pub fn set_overrides(&mut self, v: Vec<(String, u32)>) {
        self.overrides = v;
    }

    /// 今日の暮らしメモ（ルナの休憩・うたた寝など）を控える。
    pub fn set_life_note(&mut self, note: Option<String>) {
        self.life_note = note;
    }

    pub fn life_note(&self) -> Option<&str> {
        self.life_note.as_deref()
    }

    /// `t` の日に話す時刻（分。声で替えた日はその時刻）
    pub fn at_for(&self, t: i64) -> u32 {
        let date = crate::ext::local_iso(t, self.offset_s);
        crate::schedule::time_on(&self.overrides, &date).unwrap_or(self.at_min)
    }

    /// `t` の日の分を、もう話したか見送ったか
    pub fn done_on(&self, t: i64) -> bool {
        let day = Some(self.day_of(t));
        self.last_day == day || self.gave_up_day == day
    }

    /// r155: 指定時刻 `t` が属するローカル日の番号（1970-01-01 からの日数）。
    pub fn day_of(&self, t: i64) -> i64 {
        (t + self.offset_s).div_euclid(DAY_S)
    }

    /// r155: 指定時刻 `t` のローカル日内経過分（0..1440）。
    pub fn minute_of(&self, t: i64) -> u32 {
        ((t + self.offset_s).rem_euclid(DAY_S) / 60) as u32
    }

    /// r155: 外部通知を 1 件観測したときに件数を積む（メール本文・件名は持たない）。
    pub fn saw(&mut self, t: i64, source: &str, kind: &str) {
        let day = self.day_of(t);
        if self.seen_day != Some(day) {
            self.seen_day = Some(day);
            self.cal_count = 0;
            self.mail_count = 0;
        }
        if matches!(source, "cal" | "calendar") || kind == "予定" {
            self.cal_count += 1;
        } else if source == "mail" || kind == "メール" {
            self.mail_count += 1;
        }
    }

    /// r155: 指定時刻 `t` のローカル日で観測した (カレンダー通知数, メール通知数) を返す。
    pub fn noticed_counts(&self, t: i64) -> (usize, usize) {
        if self.seen_day == Some(self.day_of(t)) {
            (self.cal_count, self.mail_count)
        } else {
            (0, 0)
        }
    }

    /// r155: 起動直後に古い日付の状態ファイルを読み直さず、すでに話した日を記録する。
    pub fn last_day(&self) -> Option<i64> {
        self.last_day
    }

    /// r155: 今日の実行・見送り・待機を純粋に判定する。
    pub fn check_due(&self, t: i64, quiet: Option<QuietSpan>) -> DueVerdict {
        let day = self.day_of(t);
        if self.last_day == Some(day) || self.gave_up_day == Some(day) {
            return DueVerdict::NotNow;
        }
        let min = self.minute_of(t);
        let at = self.at_for(t);
        if min < at {
            return DueVerdict::NotNow;
        }
        if quiet.is_some_and(|q| q.contains(min)) {
            return DueVerdict::GiveUp("夜の静かな時間に入った");
        }
        if min >= at + GIVE_UP_AFTER_MIN {
            return DueVerdict::GiveUp("90分を過ぎた");
        }
        DueVerdict::Due
    }

    /// r155: 今日の分を発話済みとして記録し、状態ファイルにも書き出す。書けなかった理由があれば返す。
    pub fn fired(&mut self, t: i64) -> Option<String> {
        let day = self.day_of(t);
        self.last_day = Some(day);
        self.pending = None;
        if let Some(path) = self.state_path.as_deref() {
            if let Err(e) = write_day(path, day) {
                return Some(format!("夜のふりかえり状態ファイルを書けない: {e}"));
            }
        }
        None
    }

    /// r155: 今日の分を見送りとして記録し、進行中・待機中の生成物を捨てる。
    pub fn give_up(&mut self, t: i64) {
        self.gave_up_day = Some(self.day_of(t));
        self.pending = None;
        self.stop_job();
    }

    /// r155: バックグラウンド生成または発話待ちがあるか。
    pub fn is_busy(&self) -> bool {
        self.job.is_some() || self.pending.is_some()
    }

    /// r155: バックグラウンドで LLM 生成中か。
    pub fn is_generating(&self) -> bool {
        self.job.is_some()
    }

    /// r155: 生成完了済みの発話文を保持しているか。
    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// r155: 待機中の発話文を取り出す（まだ無ければ None）。
    pub fn take_pending(&mut self) -> Option<ReadyRecap> {
        self.pending.take()
    }

    /// r155: 待機中の発話文をセットする。
    pub fn set_pending(&mut self, recap: ReadyRecap) {
        self.pending = Some(recap);
    }

    /// r155: バックグラウンド LLM 生成を停止するよう要求する。
    pub fn stop_job(&mut self) {
        if let Some(job) = &self.job {
            job.stop.store(true, Ordering::Relaxed);
        }
    }

    /// r155: LLM バックグラウンド生成を開始する（既に生成中/待機中なら何もしない）。
    pub fn start_job(
        &mut self,
        summarizer: Summarizer,
        agenda: &[String],
        turns: &[(String, String)],
        counts: EveningCounts,
    ) {
        self.start_job_with_life(summarizer, agenda, turns, counts, None);
    }

    /// 暮らしメモ（こむぎやルナの 1 日の様子）を添えて LLM バックグラウンド生成を開始する。
    pub fn start_job_with_life(
        &mut self,
        summarizer: Summarizer,
        agenda: &[String],
        turns: &[(String, String)],
        counts: EveningCounts,
        life_note: Option<&str>,
    ) {
        if self.job.is_some() || self.pending.is_some() {
            return;
        }
        let fallback = fallback_script(agenda.len(), turns.len(), counts);
        let input = build_prompt_input_with_life(agenda, turns, counts, life_note);
        if input.is_empty() || (agenda.is_empty() && turns.is_empty() && !counts.has_any()) {
            self.pending = Some(ReadyRecap {
                text: fallback,
                used_llm: false,
                agenda_count: agenda.len(),
                turn_count: turns.len(),
                counts,
            });
            return;
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let res = summarizer(SYSTEM_PROMPT, &input, &stop_bg);
            let _ = tx.send(res);
        });
        self.job = Some(RecapJob {
            rx,
            stop,
            handle: Some(handle),
            agenda_count: agenda.len(),
            turn_count: turns.len(),
            counts,
            fallback,
        });
    }

    /// r155: バックグラウンド生成を非ブロッキングで確認する。
    pub fn poll_job(&mut self) -> JobPoll {
        let Some(job) = self.job.as_ref() else {
            return JobPoll::NoneOrRunning;
        };
        let msg = match job.rx.try_recv() {
            Ok(v) => Ok(v),
            Err(mpsc::TryRecvError::Empty) => return JobPoll::NoneOrRunning,
            Err(mpsc::TryRecvError::Disconnected) => Err(()),
        };

        let mut job = match self.job.take() {
            Some(j) => j,
            None => return JobPoll::NoneOrRunning,
        };
        if let Some(h) = job.handle.take() {
            let _ = h.join();
        }
        let stopped = job.stop.load(Ordering::Relaxed);
        if stopped {
            return JobPoll::Aborted("会話割り込みのため生成を中断");
        }

        let (recap, note) = match msg {
            Ok(Ok(raw)) => {
                let cleaned = clean_reply(&raw);
                if cleaned.is_empty() {
                    (
                        ReadyRecap {
                            text: job.fallback,
                            used_llm: false,
                            agenda_count: job.agenda_count,
                            turn_count: job.turn_count,
                            counts: job.counts,
                        },
                        Some("夜のふりかえり: 生成文が空のため定型文を使う".to_string()),
                    )
                } else {
                    (
                        ReadyRecap {
                            text: cleaned,
                            used_llm: true,
                            agenda_count: job.agenda_count,
                            turn_count: job.turn_count,
                            counts: job.counts,
                        },
                        None,
                    )
                }
            }
            Ok(Err(e)) => {
                if e == STREAM_STOPPED {
                    return JobPoll::Aborted("ストリーム停止のため中断");
                }
                (
                    ReadyRecap {
                        text: job.fallback,
                        used_llm: false,
                        agenda_count: job.agenda_count,
                        turn_count: job.turn_count,
                        counts: job.counts,
                    },
                    Some(format!("夜のふりかえり: LLM 失敗のため定型文を使う ({e})")),
                )
            }
            Err(()) => (
                ReadyRecap {
                    text: job.fallback,
                    used_llm: false,
                    agenda_count: job.agenda_count,
                    turn_count: job.turn_count,
                    counts: job.counts,
                },
                Some("夜のふりかえり: 生成スレッドが途中終了したため定型文を使う".to_string()),
            ),
        };
        JobPoll::Ready(recap, note)
    }

    /// r155: 終了時に進行中のバックグラウンド生成へ停止を伝えて回収する。
    pub fn finish(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.stop.store(true, Ordering::Relaxed);
            if let Some(h) = job.handle.take() {
                let _ = h.join();
            }
        }
    }
}

/// r155: 今日の予定ファイルから予定タイトルを最大 5 件・各 30 字で読み出す。
pub fn read_agenda_items(path: Option<&Path>, today: &str) -> Vec<String> {
    let Some(path) = path else {
        return Vec::new();
    };
    let Some(raw) = crate::ext::read_agenda(path, today) else {
        return Vec::new();
    };
    parse_agenda_items(&raw)
}

/// r155: `ext::read_agenda` が返した 1 行または複数行テキストを最大 5 件・各 30 字へ整形する。
pub fn parse_agenda_items(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(['\n', '、']) {
        let cleaned = clean(&sanitize(part), MAX_AGENDA_ITEM_CHARS);
        if cleaned.is_empty() {
            continue;
        }
        out.push(cleaned);
        if out.len() >= MAX_AGENDA_ITEMS {
            break;
        }
    }
    out
}

/// r155: 会話ターン群を新しい側から収まるだけ並べて文字列を作る（`memory::summary_input` 準拠）。
pub fn format_turns(turns: &[(String, String)], budget_chars: usize) -> String {
    if budget_chars == 0 || turns.is_empty() {
        return String::new();
    }
    let mut kept = Vec::new();
    let mut used = 0usize;
    for (heard, reply) in turns.iter().rev() {
        let user = sanitize(heard);
        let luna = cap_chars(&sanitize(reply), MAX_REPLY_HEAD_CHARS);
        if user.is_empty() && luna.is_empty() {
            continue;
        }
        let line = match (user.is_empty(), luna.is_empty()) {
            (false, false) => format!("ユーザー: {user} / ルナ: {luna}"),
            (false, true) => format!("ユーザー: {user}"),
            (true, false) => format!("ルナ: {luna}"),
            (true, true) => unreachable!(),
        };
        let line_chars = line.chars().count() + 1;
        if used + line_chars > budget_chars {
            if kept.is_empty() {
                kept.push(cap_chars(&line, budget_chars.saturating_sub(1)));
            }
            break;
        }
        used += line_chars;
        kept.push(line);
    }
    kept.reverse();
    kept.join("\n")
}

/// r155: 予定・会話履歴・件数のみから LLM 入力テキストを作る（約 1500 字以内、メール本文・件名は一切含めない）。
pub fn build_prompt_input(
    agenda: &[String],
    turns: &[(String, String)],
    counts: EveningCounts,
) -> String {
    build_prompt_input_with_life(agenda, turns, counts, None)
}

pub fn build_prompt_input_with_life(
    agenda: &[String],
    turns: &[(String, String)],
    counts: EveningCounts,
    life_note: Option<&str>,
) -> String {
    let mut sections = Vec::new();

    if !agenda.is_empty() {
        let mut lines = Vec::with_capacity(agenda.len().min(MAX_AGENDA_ITEMS) + 1);
        lines.push("今日の予定:".to_string());
        for item in agenda.iter().take(MAX_AGENDA_ITEMS) {
            let trimmed = cap_chars(&sanitize(item), MAX_AGENDA_ITEM_CHARS);
            if !trimmed.is_empty() {
                lines.push(format!("- {trimmed}"));
            }
        }
        if lines.len() > 1 {
            sections.push(lines.join("\n"));
        }
    }

    let mut count_parts = Vec::new();
    if counts.cal_notices > 0 {
        count_parts.push(format!("予定のお知らせ {}件", counts.cal_notices));
    }
    if counts.mail_notices > 0 {
        count_parts.push(format!("メールのお知らせ {}件", counts.mail_notices));
    }
    if counts.pomodoro > 0 {
        count_parts.push(format!("集中（ポモドーロ） {}回", counts.pomodoro));
    }
    if !count_parts.is_empty() {
        sections.push(format!("今日の件数: {}", count_parts.join("、")));
    }

    if let Some(note) = life_note {
        let cleaned = cap_chars(&sanitize(note), 160);
        if !cleaned.is_empty() {
            sections.push(format!("今日の部屋の様子: {cleaned}"));
        }
    }

    let head = sections.join("\n");
    let head_chars = head.chars().count();
    let turns_header = "今日の会話:\n";
    let reserve = head_chars + turns_header.chars().count() + usize::from(!head.is_empty());
    let turn_budget = MAX_INPUT_CHARS.saturating_sub(reserve);
    let turns_body = format_turns(turns, turn_budget);
    if !turns_body.is_empty() {
        sections.push(format!("{turns_header}{turns_body}"));
    }

    cap_chars(&sections.join("\n"), MAX_INPUT_CHARS)
}

/// r155: LLM なし・失敗時・記憶なし時に話す決まり文句のフォールバックを作る。
pub fn fallback_script(agenda_count: usize, turn_count: usize, counts: EveningCounts) -> String {
    let schedule_n = if agenda_count > 0 {
        agenda_count
    } else {
        counts.cal_notices
    };
    let mut parts = Vec::new();
    if schedule_n > 0 {
        parts.push(format!("今日は予定が{schedule_n}件あったね。"));
    }
    if turn_count > 0 {
        parts.push(format!("ルナとは{turn_count}回お話ししたよ。"));
    }
    if parts.is_empty() && counts.mail_notices > 0 {
        parts.push(format!("メールの知らせが{}件届いていたよ。", counts.mail_notices));
    }
    if parts.is_empty() && counts.pomodoro > 0 {
        parts.push(format!("今日は{}回集中してがんばったね。", counts.pomodoro));
    }
    if parts.is_empty() {
        "今日もおつかれさま。ゆっくり休んでね。".to_string()
    } else {
        parts.push("おつかれさま、ゆっくり休んでね。".to_string());
        cap_chars(&parts.join(""), MAX_CHARS)
    }
}

/// r155: LLM が返したテキストから Markdown 装飾や箇条書きを外し、発話向け整形を通して 150 字以内にする。
pub fn clean_reply(raw: &str) -> String {
    let mut stripped_lines = Vec::new();
    for line in raw.lines() {
        let mut s = line.trim();
        if s.starts_with("```") {
            continue;
        }
        s = s.trim_start_matches('#').trim();
        for prefix in ["- ", "* ", "・", "• ", "1. ", "2. ", "3. ", "4. ", "5. "] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim();
                break;
            }
        }
        let no_md = s.replace(['*', '`'], "");
        let t = no_md.trim();
        if !t.is_empty() {
            stripped_lines.push(t.to_string());
        }
    }
    let joined = stripped_lines.join(" ");
    let (jp, _) = keep_japanese(&joined);
    if jp.is_empty() {
        return String::new();
    }
    let Some(shaped) = shape_reply(&jp, MAX_CHARS) else {
        return String::new();
    };
    let (toned, _) = casual_tone(&shaped);
    cap_chars(toned.trim(), MAX_CHARS)
}

/// r155: 文字数ベースで `max_chars` 以内に切る（ちょうど収まればそのまま返す）。
pub fn cap_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let clipped: String = s.chars().take(max_chars).collect();
    clipped.trim_end().to_string()
}

fn read_day(path: &Path) -> Option<i64> {
    let raw = fs::read_to_string(path).ok()?;
    raw.trim().parse::<i64>().ok()
}

fn write_day(path: &Path, day: i64) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let tmp = path.with_extension("tmp");
    let mut f = open_mode_600(&tmp)?;
    writeln!(f, "{day}")?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, path)
}

fn open_mode_600(path: &Path) -> std::io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::Clock;
    use std::sync::Arc;

    const JST: i64 = 9 * 3600;
    const BASE_DAY_S: i64 = 20_000 * DAY_S - JST; // 20000日目の 00:00 JST

    fn jst_at(day_offset: i64, hh: i64, mm: i64) -> i64 {
        BASE_DAY_S + day_offset * DAY_S + hh * 3600 + mm * 60
    }

    fn sim_clock() -> Clock {
        Clock::simulated(JST, (21, 30, 0), 1)
    }

    #[test]
    fn due_before_at_after_once_per_day_and_rollover() {
        let mut e = EveningRecap::new(DEFAULT_AT_MIN, JST, sim_clock(), None);

        assert_eq!(e.check_due(jst_at(0, 21, 29), None), DueVerdict::NotNow);
        assert_eq!(e.check_due(jst_at(0, 21, 30), None), DueVerdict::Due);
        assert_eq!(e.check_due(jst_at(0, 22, 10), None), DueVerdict::Due);

        assert!(e.fired(jst_at(0, 21, 30)).is_none());
        assert_eq!(e.check_due(jst_at(0, 21, 31), None), DueVerdict::NotNow);
        assert_eq!(e.check_due(jst_at(0, 22, 0), None), DueVerdict::NotNow);

        // 翌日になればまた対象になる
        assert_eq!(e.check_due(jst_at(1, 21, 29), None), DueVerdict::NotNow);
        assert_eq!(e.check_due(jst_at(1, 21, 30), None), DueVerdict::Due);
    }

    #[test]
    fn a_changed_time_moves_due_and_give_up() {
        let mut e = EveningRecap::new(DEFAULT_AT_MIN, JST, sim_clock(), None);
        let day1 = crate::ext::local_iso(jst_at(1, 12, 0), JST)[..10].to_string();
        e.set_overrides(vec![(day1, 22 * 60), ("default".into(), 21 * 60)]);
        // ずっとの分（21:00）
        assert_eq!(e.check_due(jst_at(0, 20, 59), None), DueVerdict::NotNow);
        assert_eq!(e.check_due(jst_at(0, 21, 0), None), DueVerdict::Due);
        // その日の分（22:00）が先に効く。見送りも 22:00 から 90 分
        assert_eq!(e.at_for(jst_at(1, 12, 0)), 22 * 60);
        assert_eq!(e.check_due(jst_at(1, 21, 30), None), DueVerdict::NotNow);
        assert_eq!(e.check_due(jst_at(1, 23, 0), None), DueVerdict::Due);
        assert!(matches!(e.check_due(jst_at(1, 23, 30), None), DueVerdict::GiveUp(_)));
        assert!(!e.done_on(jst_at(1, 23, 0)));
        e.fired(jst_at(1, 23, 0));
        assert!(e.done_on(jst_at(1, 23, 10)));
    }

    #[test]
    fn due_gives_up_after_90_min_or_quiet_start() {
        let e = EveningRecap::new(DEFAULT_AT_MIN, JST, sim_clock(), None);

        // 21:30 + 90分 = 23:00 → 見送り
        assert_eq!(
            e.check_due(jst_at(0, 22, 59), None),
            DueVerdict::Due
        );
        assert_eq!(
            e.check_due(jst_at(0, 23, 0), None),
            DueVerdict::GiveUp("90分を過ぎた")
        );

        // 22:00〜07:00 の無音帯に入ったらその時点で見送り
        let quiet = QuietSpan::parse("22:00-07:00");
        assert!(quiet.is_some());
        assert_eq!(e.check_due(jst_at(0, 21, 59), quiet), DueVerdict::Due);
        assert_eq!(
            e.check_due(jst_at(0, 22, 0), quiet),
            DueVerdict::GiveUp("夜の静かな時間に入った")
        );
    }

    #[test]
    fn give_up_suppresses_rest_of_day_until_next_day() {
        let mut e = EveningRecap::new(DEFAULT_AT_MIN, JST, sim_clock(), None);
        let quiet = QuietSpan::parse("22:00-07:00");

        assert_eq!(
            e.check_due(jst_at(0, 22, 5), quiet),
            DueVerdict::GiveUp("夜の静かな時間に入った")
        );
        e.give_up(jst_at(0, 22, 5));
        assert_eq!(e.check_due(jst_at(0, 22, 10), None), DueVerdict::NotNow);
        assert_eq!(e.check_due(jst_at(1, 21, 30), quiet), DueVerdict::Due);
    }

    #[test]
    fn state_file_round_trip_and_permissions() {
        let dir = std::env::temp_dir().join(format!(
            "evening_state_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("evening-recap-state.txt");
        let t = jst_at(0, 21, 35);

        let mut first = EveningRecap::new(DEFAULT_AT_MIN, JST, sim_clock(), Some(path.clone()));
        assert_eq!(first.check_due(t, None), DueVerdict::Due);
        assert!(first.fired(t).is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let second = EveningRecap::new(DEFAULT_AT_MIN, JST, sim_clock(), Some(path));
        assert_eq!(second.last_day(), Some(second.day_of(t)));
        assert_eq!(second.check_due(t + 60, None), DueVerdict::NotNow);
        assert_eq!(second.check_due(jst_at(1, 21, 30), None), DueVerdict::Due);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn agenda_items_and_turns_are_capped_and_mail_text_never_leaks() {
        let raw_agenda = "10:00 朝の定例ミーティングの長いタイトルを確認する会\n\
                          11:30 設計レビュー\n\
                          13:00 昼食\n\
                          15:00 コードレビュー\n\
                          17:00 デモ準備\n\
                          19:00 反映作業（6件目は落ちる）";
        let agenda = parse_agenda_items(raw_agenda);
        assert_eq!(agenda.len(), MAX_AGENDA_ITEMS);
        for item in &agenda {
            assert!(item.chars().count() <= MAX_AGENDA_ITEM_CHARS);
        }
        assert!(!agenda.iter().any(|s| s.contains("6件目")));

        let mut turns = Vec::new();
        for i in 0..40 {
            turns.push((
                format!("話題番号{i:02}について相談したいことがたくさんあります今日もよろしくお願いします"),
                format!("うん、話題番号{i:02}の件だね。まずは順を追って整理してみようか。長い返答もここで切るよ"),
            ));
        }
        let counts = EveningCounts {
            cal_notices: 2,
            mail_notices: 3,
            pomodoro: 1,
        };
        let prompt = build_prompt_input(&agenda, &turns, counts);

        assert!(prompt.chars().count() <= MAX_INPUT_CHARS);
        // 新しい側のターンが優先して残る
        assert!(prompt.contains("話題番号39"));
        // メールは件数だけが入る
        assert!(prompt.contains("メールのお知らせ 3件"));
        assert!(!prompt.contains("Subject:"));
        assert!(!prompt.contains("Body:"));
    }

    #[test]
    fn fallback_variants_drop_zero_parts() {
        assert_eq!(
            fallback_script(0, 0, EveningCounts::default()),
            "今日もおつかれさま。ゆっくり休んでね。"
        );
        assert_eq!(
            fallback_script(2, 0, EveningCounts::default()),
            "今日は予定が2件あったね。おつかれさま、ゆっくり休んでね。"
        );
        assert_eq!(
            fallback_script(0, 5, EveningCounts::default()),
            "ルナとは5回お話ししたよ。おつかれさま、ゆっくり休んでね。"
        );
        assert_eq!(
            fallback_script(
                2,
                7,
                EveningCounts {
                    cal_notices: 1,
                    mail_notices: 3,
                    pomodoro: 2
                }
            ),
            "今日は予定が2件あったね。ルナとは7回お話ししたよ。おつかれさま、ゆっくり休んでね。"
        );
        assert_eq!(
            fallback_script(
                0,
                0,
                EveningCounts {
                    cal_notices: 0,
                    mail_notices: 2,
                    pomodoro: 0
                }
            ),
            "メールの知らせが2件届いていたよ。おつかれさま、ゆっくり休んでね。"
        );
    }

    #[test]
    fn clean_reply_strips_markdown_and_caps_150_chars() {
        let noisy = "# ふりかえり\n- **今日は** 予定が2件あったね。\n* ゆっくり休んでね。";
        let cleaned = clean_reply(noisy);
        assert!(!cleaned.contains('#'));
        assert!(!cleaned.contains('*'));
        assert!(!cleaned.starts_with('-'));
        assert!(cleaned.contains("今日は"));

        let long = "あいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほ".repeat(8);
        let capped = clean_reply(&long);
        assert!(capped.chars().count() <= MAX_CHARS);
        assert!(!capped.is_empty());
    }

    #[test]
    fn background_job_stops_on_barge_in_and_recovers_on_next_try() {
        let mut e = EveningRecap::new(DEFAULT_AT_MIN, JST, sim_clock(), None);

        let cancel_seen = Arc::new(AtomicBool::new(false));
        let cancel_flag = Arc::clone(&cancel_seen);
        let summarizer: Summarizer = Arc::new(move |_p, _i, stop| {
            while !stop.load(Ordering::Relaxed) {
                std::thread::yield_now();
            }
            cancel_flag.store(true, Ordering::Relaxed);
            Err(STREAM_STOPPED.to_string())
        });

        e.start_job(
            summarizer,
            &["定例".to_string()],
            &[("おはよう".to_string(), "おはよ".to_string())],
            EveningCounts::default(),
        );
        assert!(e.is_generating());
        e.stop_job();
        for _ in 0..500 {
            match e.poll_job() {
                JobPoll::Aborted(_) => break,
                JobPoll::NoneOrRunning => std::thread::sleep(std::time::Duration::from_millis(1)),
                JobPoll::Ready(_, _) => panic!("中断時に Ready にはならないはず"),
            }
        }
        assert!(cancel_seen.load(Ordering::Relaxed));
        assert!(!e.is_generating());
        // 中断時は last_day を立てないので同日の再試行ができる
        assert_eq!(e.check_due(jst_at(0, 21, 36), None), DueVerdict::Due);
    }

    #[test]
    fn prompt_input_includes_life_note_when_present() {
        let s = build_prompt_input_with_life(
            &[],
            &[],
            EveningCounts::default(),
            Some("こむぎは2回遊んだ、別の部屋へよくお出かけしていた"),
        );
        assert!(s.contains("今日の部屋の様子: こむぎは2回遊んだ"), "{s}");
    }
}
