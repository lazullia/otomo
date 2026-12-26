//! r158: task-runner。本体（`--task-ask --task-queue DIR`）が聞き返しの後に置いた作業の札を 1 件ずつ拾い、
//! `claude -p`（読む・調べる道具だけ）か `agy -p --sandbox` に渡して、結果を inbox（r18 の形）に 1 件置く。既定はオフ。
//!
//! - 札の動き: `{id}.json`（待ち）→ `{id}.running`（動かしている）→ `{id}.done` / `.failed` / `.skipped`（回数の上限）/
//!   `.invalid`（読めない）/ `.cancelled`（止める札で止めた）。終わった札は `KEEP_FINISHED_S` 秒で消す。立ち上げたときに残っている `.running` は、前の回が
//!   途中で止まったものとして `.failed` にし、inbox に一言置く
//! - 止める札: 本体が「さっきの依頼やめて」で `{id}.cancel`（0600）を置く。動かしている間は `exec::run` が 50 ms ごとに見て
//!   group ごと SIGTERM → SIGKILL、待っている札なら CLI を動かさずに `.cancelled` にする。どちらも inbox に `CANCELLED_SUMMARY`。
//!   札の無くなった止める札は消す
//! - 時間: `timeout_s` 0（既定）は上限なし（CLI が終わるか止める札まで待つ）。1 以上なら秒で止める
//! - 同時に 1 件: 置き場の `.runner.lock`（持ち主の pid）で task-runner を 1 つに限り、その中で 1 件ずつ順に動かす
//! - 回数の上限: 置き場の `.runner-history`（始めた時刻の UNIX 秒だけ）で直近 1 時間を数える。超えたら動かさず `.skipped` にし、
//!   inbox に「今は回数の上限」と置く（黙って捨てない）
//! - 作業の場所: `work_dir/{id}`（毎回新しく空で 0700）を cwd と `--add-dir` にし、終わったら中ごと消す
//! - 報告（`report_dir`、既定なし）: inbox と同じときに `report-{id}.json`（0600）も置く。うまくいったときは答えの全文（伏せ字をかける）。
//!   discord-bridge が拾って Discord に書き、消す（トークンは bridge だけが持つ）
//! - 記録（0600・追記）: id・頼む先・始め/終わり・終わり方・経過・字数・回数の上限だけ。頼みの文と CLI の出力は書かない
pub mod cal;
pub mod config;
pub mod exec;
pub mod guard;
pub mod guard_time;
pub mod hold;
pub mod job;
pub mod kb;
pub mod notify;
pub mod probe;
pub mod redact;
pub mod result;
pub mod search;

use config::Config;
use exec::End;
use job::{Job, Target};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// inbox の要約の上限（字。本体の `inbox::SUMMARY_CHARS` と同じ）
pub const SUMMARY_CHARS: usize = 120;
/// inbox の件名の上限（字。本体の `inbox::TITLE_CHARS` と同じ）
pub const TITLE_CHARS: usize = 40;
/// 報告（`report_dir`）の本文の上限（字）。Discord では 1900 字ごとに分けて書く
pub const REPORT_CHARS: usize = 6000;
/// 終わった札を残す時間（秒）
pub const KEEP_FINISHED_S: i64 = 7 * 24 * 3600;
pub const LOCK_NAME: &str = ".runner.lock";
pub const HISTORY_NAME: &str = ".runner-history";
/// 止める札の拡張子（`{id}.cancel`。本体の `task_ask` が置く）
pub const CANCEL_EXT: &str = "cancel";
/// 止めたときの inbox の要約（Luna が読む一言）
pub const CANCELLED_SUMMARY: &str = "依頼を止めたよ。";
/// 止めたときの inbox の `status`（本体の inbox は知らない値も読む）
pub const CANCELLED_STATUS: &str = "cancelled";

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// UNIX 秒 → `YYYY-MM-DDTHH:MM:SSZ`（UTC）
pub fn iso_utc(t: i64) -> String {
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Howard Hinnant の civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// 0600 で開く（無ければ作る。前からあって緩ければ締める）
pub fn open_private(path: &Path, append: bool) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut o = std::fs::OpenOptions::new();
    o.create(true).mode(0o600);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    let f = o.open(path)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(f)
}

/// 0600 で書いてから名前を替える（読む側が書きかけを見ないように。頭が `.` の名前は inbox も置き場も読まない）
pub fn write_private_atomic(dir: &Path, name: &str, body: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{name}.tmp"));
    let dst = dir.join(name);
    let r = (|| {
        let mut f = open_private(&tmp, false)?;
        f.write_all(body)?;
        f.sync_all()?;
        std::fs::rename(&tmp, &dst)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.map(|_| dst)
}

struct ChildGuard(Option<std::process::Child>);

impl ChildGuard {
    fn as_mut(&mut self) -> &mut std::process::Child {
        self.0.as_mut().expect("child already finished")
    }
    fn finished(&mut self) {
        self.0 = None;
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut ch) = self.0.take() {
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }
}

/// 子プロセスへ標準入力を渡し、標準出力と終了状態を得る。
/// `timeout` を付けたときは上限を超えたら kill して誤りを返す。
/// 途中のどの失敗でも子を kill してから wait し、ゾンビや取り残しを残さない。
pub(crate) fn run_with_stdin(
    mut cmd: std::process::Command,
    input: &[u8],
    label: &str,
    timeout: Option<Duration>,
) -> Result<std::process::Output, String> {
    use std::io::Read;
    use std::process::{Output, Stdio};
    use std::time::Instant;

    let child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{label} を起動できない（{}）", e.kind()))?;
    let mut ch = ChildGuard(Some(child));
    let started = Instant::now();
    {
        let mut stdin = ch
            .as_mut()
            .stdin
            .take()
            .ok_or_else(|| format!("{label} に渡せない"))?;
        stdin
            .write_all(input)
            .map_err(|_| format!("{label} に渡せない"))?;
    }

    let Some(limit) = timeout else {
        let mut stdout = Vec::new();
        if let Some(mut out) = ch.as_mut().stdout.take() {
            out.read_to_end(&mut stdout)
                .map_err(|e| format!("{label} を待てない（{}）", e.kind()))?;
        }
        let status = ch
            .as_mut()
            .wait()
            .map_err(|e| format!("{label} を待てない（{}）", e.kind()))?;
        ch.finished();
        return Ok(Output {
            status,
            stdout,
            stderr: Vec::new(),
        });
    };

    let reader = ch.as_mut().stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            out.read_to_end(&mut buf).map(|_| buf)
        })
    });
    let status = loop {
        match ch.as_mut().try_wait() {
            Ok(Some(st)) => {
                ch.finished();
                break st;
            }
            Ok(None) => {
                if started.elapsed() >= limit {
                    return Err(format!("{label} が時間内に終わらない"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("{label} を待てない（{}）", e.kind())),
        }
    };
    let stdout = match reader {
        Some(h) => match h.join() {
            Ok(Ok(buf)) => buf,
            Ok(Err(e)) => return Err(format!("{label} を待てない（{}）", e.kind())),
            Err(_) => return Err(format!("{label} を待てない")),
        },
        None => Vec::new(),
    };
    Ok(Output {
        status,
        stdout,
        stderr: Vec::new(),
    })
}

/// 記録（中身は書かない。決めた鍵=値だけ）
pub struct Log {
    file: Option<std::fs::File>,
}

impl Log {
    pub fn open(path: Option<&Path>) -> std::io::Result<Self> {
        let file = match path {
            Some(p) => {
                if let Some(d) = p.parent() {
                    std::fs::create_dir_all(d)?;
                }
                Some(open_private(p, true)?)
            }
            None => None,
        };
        Ok(Self { file })
    }
    pub fn line(&mut self, m: &str) {
        let l = format!("{} task-runner {m}\n", iso_utc(unix_now()));
        match self.file.as_mut() {
            Some(f) => {
                let _ = f.write_all(l.as_bytes());
            }
            None => eprint!("{l}"),
        }
    }
}

/// 置き場のロック（task-runner を 1 つに限る）。落とすと消える
pub struct Lock {
    path: PathBuf,
}

pub(crate) fn alive(pid: i32) -> bool {
    // SAFETY: シグナル 0 は送らずに確かめるだけ
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

impl Lock {
    pub fn take(queue: &Path) -> Result<Self, String> {
        let path = queue.join(LOCK_NAME);
        for _ in 0..2 {
            let o = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path);
            match o {
                Ok(mut f) => {
                    let _ = writeln!(f, "{}", std::process::id());
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let pid = std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|s| s.trim().parse::<i32>().ok())
                        .unwrap_or(0);
                    if alive(pid) {
                        return Err(format!("別の task-runner（pid {pid}）が動いている"));
                    }
                    let _ = std::fs::remove_file(&path);
                }
                Err(e) => return Err(format!("ロックを作れない（{}）", e.kind())),
            }
        }
        Err("ロックを作れない".into())
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 共通履歴の既定 source（ルナの置き場）
pub const SOURCE_LUNA: &str = "luna";

/// 共通履歴（`state_dir/.runner-history`）の 1 行（`<unix> <source>`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub ts: i64,
    pub source: String,
}

fn parse_history_line(line: &str) -> Option<HistoryEntry> {
    let mut parts = line.split_whitespace();
    let ts = parts.next()?.parse::<i64>().ok()?;
    let source = match parts.next() {
        None => SOURCE_LUNA.to_string(),
        Some(s) => {
            if parts.next().is_some()
                || s.is_empty()
                || s.len() > 32
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return None;
            }
            s.to_string()
        }
    };
    Some(HistoryEntry { ts, source })
}

/// 直近 1 時間に始めた時刻（UNIX 秒）
pub fn read_history(queue: &Path, now: i64) -> Vec<i64> {
    std::fs::read_to_string(queue.join(HISTORY_NAME))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse::<i64>().ok())
        .filter(|t| now - *t < 3600 && *t <= now)
        .collect()
}

fn write_history(queue: &Path, v: &[i64]) -> std::io::Result<()> {
    let body: String = v.iter().map(|t| format!("{t}\n")).collect();
    write_private_atomic(queue, HISTORY_NAME, body.as_bytes()).map(|_| ())
}

/// B18: `state_dir/.runner-history` から直近 1 時間の履歴を読む（数値だけの旧行は `luna` 扱い）
pub fn read_shared_history(state_dir: &Path, now: i64) -> Vec<HistoryEntry> {
    let path = state_dir.join(HISTORY_NAME);
    if !std::fs::symlink_metadata(&path)
        .ok()
        .is_some_and(|m| m.file_type().is_file())
    {
        return Vec::new();
    }
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(parse_history_line)
        .filter(|e| now - e.ts < 3600 && e.ts <= now)
        .collect()
}

/// B18: `state_dir/.runner-history` へ `<unix> <source>` の行を 0600 で書き出す
pub fn write_shared_history(state_dir: &Path, v: &[HistoryEntry]) -> std::io::Result<()> {
    let body: String = v
        .iter()
        .map(|e| format!("{} {}\n", e.ts, e.source))
        .collect();
    write_private_atomic(state_dir, HISTORY_NAME, body.as_bytes()).map(|_| ())
}

/// 声で読む要約にそろえる: 改行・表・強調の記号・URL を落とし、空白を 1 つにして `SUMMARY_CHARS` 字で切る
pub fn summarize(out: &str) -> String {
    let mut words = Vec::new();
    for w in out.split_whitespace() {
        if w.starts_with("http://") || w.starts_with("https://") || w.starts_with("```") {
            continue;
        }
        let w: String = w
            .chars()
            .filter(|c| !c.is_control() && !"#*`|>_[]{}<".contains(*c))
            .collect();
        // 箇条書きの印だけの語（「-」「・」「•」）も落とす
        if !w.is_empty() && !matches!(w.as_str(), "-" | "・" | "•" | "–") {
            words.push(w);
        }
    }
    let s = words.join(" ");
    let s = s.trim_start_matches(['-', '・', ' ']);
    s.chars()
        .take(SUMMARY_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

fn short_title(job_title: &str) -> String {
    let t: String = job_title.chars().take(16).collect();
    if job_title.chars().count() > 16 {
        format!("{t}…")
    } else {
        t
    }
}

/// inbox に 1 件置く（本体の `inbox::parse` が読む形: title・summary・importance・created・status）
pub fn write_inbox(
    dir: &Path,
    id: &str,
    target: Option<Target>,
    summary: &str,
    status: &str,
    now: i64,
) -> std::io::Result<PathBuf> {
    let title = target.map(Target::title).unwrap_or("作業の札");
    let v = serde_json::json!({
        "title": title.chars().take(TITLE_CHARS).collect::<String>(),
        "summary": summary.chars().take(SUMMARY_CHARS).collect::<String>(),
        "importance": "normal",
        "created": iso_utc(now),
        "status": status,
    });
    write_private_atomic(dir, &format!("task-{id}.json"), v.to_string().as_bytes())
}

/// 報告を 1 件置く（`report-{id}.json`、0600）。discord-bridge が読む形:
/// `title`（札の件名）・`status`（inbox と同じ）・`body`（伏せ字をかけて `REPORT_CHARS` 字まで）・`created`
pub fn write_report(
    dir: &Path,
    id: &str,
    title: &str,
    status: &str,
    body: &str,
    now: i64,
) -> std::io::Result<PathBuf> {
    make_private_dir(dir)?;
    let body = redact::redact(body.trim()).text;
    let v = serde_json::json!({
        "title": title.chars().take(TITLE_CHARS).collect::<String>(),
        "status": status,
        "body": body.chars().take(REPORT_CHARS).collect::<String>(),
        "created": iso_utc(now),
    });
    write_private_atomic(dir, &format!("report-{id}.json"), v.to_string().as_bytes())
}

/// ノートの本文の上限（字）
pub const NOTE_CHARS: usize = 20_000;

/// その時刻の Mac の暦（年, 月, 日, 時, 分）。ノートの名前と日時はオーナーの時刻で書く
pub fn local_ymdhm(t: i64) -> (i32, u32, u32, u32, u32) {
    // SAFETY: localtime_r は渡した tm にだけ書く
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let tt = t as libc::time_t;
    unsafe { libc::localtime_r(&tt, &mut tm) };
    (
        tm.tm_year + 1900,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
        tm.tm_hour as u32,
        tm.tm_min as u32,
    )
}

/// ファイル名に使える件名（Obsidian と Finder で困る字を外し、40 字まで）
pub fn note_name(title: &str) -> String {
    let s: String = title
        .chars()
        .filter(|c| !c.is_control() && !"/\\:*?\"<>|#^[]".contains(*c))
        .take(40)
        .collect();
    let s = s.trim().trim_start_matches('.').trim().to_string();
    if s.is_empty() {
        "調べもの".into()
    } else {
        s
    }
}

/// ノートを 1 件置く（`{日付} {件名}.md`、0600。同じ名前があれば ` (2)` などを付ける。上書きしない）
pub fn write_note(
    dir: &Path,
    title: &str,
    target: Option<Target>,
    request: &str,
    body: &str,
    now: i64,
) -> std::io::Result<PathBuf> {
    make_private_dir(dir)?;
    let (y, mo, d, h, mi) = local_ymdhm(now);
    let name = note_name(title);
    let who = target
        .map(|t| t.title().trim_end_matches("への作業"))
        .unwrap_or("?");
    let body: String = redact::redact(body.trim()).text.chars().take(NOTE_CHARS).collect();
    let text = format!(
        "# {name}\n\n- 日時: {y:04}-{mo:02}-{d:02} {h:02}:{mi:02}\n- 頼んだ先: {who}\n- 頼んだこと: {}\n\n## 答え\n\n{body}\n",
        redact::redact(request.trim()).text
    );
    for n in 1..100 {
        let file = if n == 1 {
            format!("{y:04}-{mo:02}-{d:02} {name}.md")
        } else {
            format!("{y:04}-{mo:02}-{d:02} {name} ({n}).md")
        };
        let p = dir.join(file);
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        match o.open(&p) {
            Ok(mut f) => {
                f.write_all(text.as_bytes())?;
                return Ok(p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("同じ名前のノートが多すぎる"))
}

/// 1 件の結末（試験と記録用）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    Ok,
    Failed,
    TimedOut,
    /// 止める札で止めた（動かしている間でも、始める前でも）
    Cancelled,
    RateLimited,
    /// 安全の確かめで動かさずに保留した
    Held,
    Invalid,
}

impl Done {
    fn suffix(&self) -> &'static str {
        match self {
            Done::Ok => "done",
            Done::Failed | Done::TimedOut => "failed",
            Done::Cancelled => "cancelled",
            Done::RateLimited => "skipped",
            Done::Held => "held",
            Done::Invalid => "invalid",
        }
    }
}

pub struct Runner {
    pub cfg: Config,
    pub log: Log,
    /// agy の設定ファイルの場所（既定は `$HOME/.gemini/antigravity-cli/settings.json`。試験では差し替える）
    pub agy_settings: Option<PathBuf>,
    /// Seatbelt 実行ファイルの場所（既定 `/usr/bin/sandbox-exec`。試験では差し替える）
    pub sandbox_exec_bin: PathBuf,
    /// つなぎの対照に使う `nc` の場所（既定 `/usr/bin/nc`。試験では差し替える）
    pub nc_bin: PathBuf,
    /// サンドボックス確かめの待ち時間（試験で差し替えられる）
    pub probe_timing: probe::ProbeTiming,
    /// この Runner を起動した時刻（UNIX 秒。`config` 保留を同じプロセスで戻さないために使う）
    pub started_at: i64,
    /// 現在時刻を返す関数（既定は `unix_now`。試験で時間帯またぎを再現するために差し替える）
    pub clock: fn() -> i64,
    needs_version_reprobe: bool,
    held_notified: HashSet<String>,
    config_held_by_me: HashSet<String>,
    quota_wait_notified: bool,
    quota_trial_job: Option<String>,
    model_work_stale_logged: bool,
    /// 起動時の確かめをやり直す時刻（落ちた・時間帯で見送ったとき。通れば `None`）
    probe_retry_at: Option<i64>,
    /// やり直しの段（`PROBE_RETRY_MIN` の添え字。通れば 0 に戻す）
    probe_retry_level: usize,
    /// 動かしている札の (id, 件名, うまくいったときの答えの全文, 頼みの文)。報告（`report_dir`）とノート（`notes_dir`）に使う
    report_job: Option<(String, String, Option<String>, String)>,
}

/// 起動時の確かめが落ちたあとのやり直しの間隔（分）。最後の値で頭打ち
pub const PROBE_RETRY_MIN: [i64; 4] = [30, 60, 120, 240];

fn refusal_reason(r: &guard::Refusal) -> hold::HoldReason {
    match r {
        guard::Refusal::Credits(_) => hold::HoldReason::Credits,
        guard::Refusal::Permissions(_) => hold::HoldReason::Permissions,
        guard::Refusal::ModeUnset => hold::HoldReason::ModeUnset,
        guard::Refusal::State(_) => hold::HoldReason::State,
        guard::Refusal::SandboxUnverified(_) => hold::HoldReason::SandboxUnverified,
        guard::Refusal::Config(_) => hold::HoldReason::Config,
    }
}

impl Runner {
    pub fn new(cfg: Config) -> Result<Self, String> {
        let mut log = Log::open(cfg.log_file.as_deref())
            .map_err(|e| format!("記録を開けない（{}）", e.kind()))?;
        for d in [&cfg.queue_dir, &cfg.work_dir] {
            make_private_dir(d).map_err(|e| format!("場所を作れない（{}）", e.kind()))?;
        }
        let combo = cfg.combo_errors();
        if !combo.is_empty() {
            log.line(&format!("event=config-combo keys={}", combo.join(" ")));
        }
        let agy_settings =
            guard::settings_path(std::env::var_os("HOME").map(PathBuf::from).as_deref());
        Ok(Self {
            cfg,
            log,
            agy_settings,
            sandbox_exec_bin: PathBuf::from(probe::DEFAULT_SANDBOX_EXEC),
            nc_bin: PathBuf::from(probe::DEFAULT_NC),
            probe_timing: probe::ProbeTiming::default(),
            started_at: unix_now(),
            clock: unix_now,
            needs_version_reprobe: false,
            held_notified: HashSet::new(),
            config_held_by_me: HashSet::new(),
            quota_wait_notified: false,
            quota_trial_job: None,
            model_work_stale_logged: false,
            probe_retry_at: None,
            probe_retry_level: 0,
            report_job: None,
        })
    }

    /// B15.3 の 2: 起動時に 1 回のサンドボックス確かめ（`safety.sandbox_check` がオンのときだけ動く）
    pub fn startup_probe(&mut self, now: i64) -> Result<(), probe::ProbeError> {
        if !self.cfg.sandbox_check {
            return Ok(());
        }
        let combo = self.cfg.combo_errors();
        if !combo.is_empty() {
            let detail = combo.join(" ");
            self.log
                .line(&format!("event=probe result=skip why=config keys={detail}"));
            return Err(probe::ProbeError {
                reason: "config",
                detail,
                write_tool_stop: false,
                write_credits_stop: false,
            });
        }
        match probe::run_startup_probe(
            &self.cfg,
            self.agy_settings.as_deref(),
            &self.sandbox_exec_bin,
            &self.nc_bin,
            self.probe_timing,
            now,
        ) {
            Ok(stamp) => {
                self.needs_version_reprobe = false;
                self.log.line(&format!(
                    "event=probe result=ok status={}",
                    stamp.result_status
                ));
                Ok(())
            }
            Err(e) => {
                if e.write_credits_stop {
                    self.write_credits_stop("probe", now);
                }
                if e.write_tool_stop {
                    self.write_tool_stop("probe", now);
                }
                self.log.line(&format!(
                    "event=probe result=fail why={} detail={}",
                    e.reason, e.detail
                ));
                Err(e)
            }
        }
    }

    /// Q3(a): `agy --version` の変化で保留していた場合、次の確かめ時に起動時の確かめを 1 回やり直す
    pub fn maybe_reprobe_on_version_change(&mut self, now: i64) {
        self.maybe_reprobe(now);
    }

    /// やり直しの時刻（試験・記録用）
    pub fn probe_retry_at(&self) -> Option<i64> {
        self.probe_retry_at
    }

    /// 起動時の確かめを、時間の見張り（`guard.enabled`）を守って行う。
    /// 静かな時間帯・モデル作業の印の間は agy を動かさずに見送り、明けたらやり直す。
    /// 落ちたとき（組み合わせの誤り以外）は 30→60→120→240 分おきにやり直す。
    /// ただし時刻が来ても、`sandbox_unverified` で保留中の札が無ければ枠を使わずに待つ（`maybe_reprobe`）
    pub fn probe_gated(&mut self, now: i64) -> Result<(), probe::ProbeError> {
        if !self.cfg.sandbox_check {
            return Ok(());
        }
        if self.cfg.guard_enabled {
            if let Some(end) =
                guard_time::quiet_block(now, &self.cfg.guard_quiet, self.cfg.guard_margin_min)
            {
                self.probe_retry_at = Some(end);
                self.log.line(&format!(
                    "event=probe result=skip why=window resume_after={end}"
                ));
                return Err(probe::ProbeError::skipped("window"));
            }
            if self.model_work_busy(now) {
                let at = now.saturating_add(PROBE_RETRY_MIN[0] * 60);
                self.probe_retry_at = Some(at);
                self.log.line(&format!(
                    "event=probe result=skip why=model_work resume_after={at}"
                ));
                return Err(probe::ProbeError::skipped("model_work"));
            }
        }
        let r = self.startup_probe(now);
        match &r {
            Ok(()) => {
                self.probe_retry_at = None;
                self.probe_retry_level = 0;
            }
            Err(e) if e.reason == "config" => self.probe_retry_at = None,
            Err(_) => {
                let idx = self.probe_retry_level.min(PROBE_RETRY_MIN.len() - 1);
                let at = now.saturating_add(PROBE_RETRY_MIN[idx] * 60);
                self.probe_retry_level = self.probe_retry_level.saturating_add(1);
                self.probe_retry_at = Some(at);
                self.log
                    .line(&format!("event=probe retry_at={at} level={idx}"));
            }
        }
        r
    }

    /// 本体の輪から毎回呼ぶ: 版の変化、またはやり直しの時刻が来ていれば `probe_gated` を行う
    pub fn maybe_reprobe(&mut self, now: i64) {
        if !self.cfg.sandbox_check {
            return;
        }
        if self.needs_version_reprobe {
            self.needs_version_reprobe = false;
            let _ = self.probe_gated(now);
            return;
        }
        if self.probe_retry_at.is_some_and(|at| now >= at) && self.has_sandbox_held() {
            let _ = self.probe_gated(now);
        }
    }

    /// `sandbox_unverified` で保留中の札があるか
    fn has_sandbox_held(&self) -> bool {
        self.held_stems().iter().any(|s| {
            hold::read_hold(&self.cfg.queue_dir, s)
                .is_some_and(|m| m.reason == hold::HoldReason::SandboxUnverified)
        })
    }

    fn policy<'a>(
        &'a self,
        mode: Option<&'a str>,
        sandbox_ok_summary: Option<&'a guard::SettingsSummary>,
    ) -> guard::Policy<'a> {
        guard::Policy {
            credits_check: self.cfg.credits_check,
            permissions_check: self.cfg.permissions_check,
            mode_flag: mode,
            allowed_rules: &self.cfg.allowed_rules,
            allowed_agent_modes: &self.cfg.allowed_agent_modes,
            probe: false,
            sandbox_ok_summary,
        }
    }

    fn write_credits_stop(&mut self, id: &str, now: i64) {
        let body = format!("{}\n", iso_utc(now));
        if let Err(e) =
            write_private_atomic(&self.cfg.state_dir, guard::CREDITS_STOP, body.as_bytes())
        {
            self.log.line(&format!(
                "job={id} target=agy event=credits-stop-fail err={:?}",
                e.kind()
            ));
        }
    }

    fn write_tool_stop(&mut self, id: &str, now: i64) {
        let body = format!("{}\n", iso_utc(now));
        if let Err(e) =
            write_private_atomic(&self.cfg.state_dir, result::TOOL_STOP, body.as_bytes())
        {
            self.log.line(&format!(
                "job={id} target=agy event=tool-stop-fail err={:?}",
                e.kind()
            ));
        }
    }

    fn clear_quota_wait(&mut self) {
        if self.cfg.quota_enabled {
            hold::remove_quota_state(&self.cfg.state_dir);
        }
        self.quota_wait_notified = false;
    }

    fn finish_trial_if(&mut self, id: &str) {
        if self.quota_trial_job.as_deref() == Some(id) {
            self.quota_trial_job = None;
        }
    }

    fn model_work_busy(&mut self, now: i64) -> bool {
        match guard_time::check_model_work_marker(&self.cfg.guard_model_work_marker, now) {
            guard_time::ModelWorkStatus::Absent => false,
            guard_time::ModelWorkStatus::Busy => true,
            guard_time::ModelWorkStatus::Stale => {
                if !self.model_work_stale_logged {
                    self.model_work_stale_logged = true;
                    self.log.line("event=model-work-stale");
                }
                false
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn hold_reason(
        &mut self,
        running: &Path,
        id: &str,
        work: Option<&Path>,
        title: &str,
        reason: hold::HoldReason,
        detail: &str,
        created: i64,
        resume_after: Option<i64>,
        now: i64,
    ) {
        self.log.line(&format!(
            "job={id} target=agy event=held why={} detail={detail}",
            reason.as_str()
        ));
        if let Some(w) = work {
            let _ = std::fs::remove_dir_all(w);
        }
        let meta = hold::HoldMeta {
            reason,
            held_at: now,
            resume_after,
            created,
        };
        if let Err(e) = hold::write_hold(&self.cfg.queue_dir, id, &meta) {
            self.log.line(&format!(
                "job={id} target=agy event=hold-write-fail err={:?}",
                e.kind()
            ));
        }
        if reason == hold::HoldReason::Config {
            self.config_held_by_me.insert(id.to_string());
        }
        if reason == hold::HoldReason::Quota {
            if !self.quota_wait_notified {
                self.quota_wait_notified = true;
                self.inbox(id, Some(Target::Agy), result::QUOTA_SUMMARY, "held", now);
            }
        } else if self.held_notified.insert(id.to_string()) {
            let s = format!("「{title}」は今は頼めないよ。");
            self.inbox(id, Some(Target::Agy), &s, "held", now);
        }
        self.finish(running, id, &Done::Held);
    }

    #[allow(clippy::too_many_arguments)]
    fn hold(
        &mut self,
        running: &Path,
        id: &str,
        work: &Path,
        title: &str,
        refusal: &guard::Refusal,
        created: i64,
        now: i64,
    ) {
        self.hold_reason(
            running,
            id,
            Some(work),
            title,
            refusal_reason(refusal),
            refusal.detail(),
            created,
            None,
            now,
        );
    }

    /// 札を終わりの名前にする。枠待ちの試しの札だったら、その印も外す
    fn finish(&mut self, from: &Path, id: &str, d: &Done) {
        self.finish_trial_if(id);
        let to = self.cfg.queue_dir.join(format!("{id}.{}", d.suffix()));
        if std::fs::rename(from, &to).is_err() {
            let _ = std::fs::remove_file(from);
        }
    }

    /// CLI を動かしたあとの終わり。agy が動けた（枠切れではなかった）ので、枠待ちの状態も外す
    fn finish_ran(&mut self, from: &Path, id: &str, t: Target, d: &Done) {
        if t == Target::Agy {
            self.clear_quota_wait();
        }
        self.finish(from, id, d);
    }

    fn cancel_path(&self, id: &str) -> PathBuf {
        self.cfg.queue_dir.join(format!("{id}.{CANCEL_EXT}"))
    }

    /// 止める札で止めた札を片づける（inbox に一言・`.cancelled` にする・止める札を消す）
    fn cancelled(
        &mut self,
        from: &Path,
        id: &str,
        t: Option<Target>,
        before_start: bool,
        now: i64,
    ) {
        self.log.line(&format!(
            "job={id} target={} event=cancelled before_start={before_start}",
            t.map(Target::key).unwrap_or("-")
        ));
        self.inbox(id, t, CANCELLED_SUMMARY, CANCELLED_STATUS, now);
        self.finish(from, id, &Done::Cancelled);
        let _ = std::fs::remove_file(self.cancel_path(id));
        let _ = std::fs::remove_dir_all(self.cfg.work_dir.join(id));
    }

    fn held_stems(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.cfg.queue_dir)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().to_str().map(String::from))
                    .filter(|n| !n.starts_with('.') && n.ends_with(".held"))
                    .map(|n| n.trim_end_matches(".held").to_string())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    /// 止める札のある待ちの札（`.json`・`.held`）を 1 件、CLI を動かさずに止める（無ければ None）
    fn cancel_one_pending(&mut self, now: i64) -> Option<(String, Done)> {
        let (stem, ext) = self
            .pending()
            .into_iter()
            .find(|s| self.cancel_path(s).exists())
            .map(|s| (s, "json"))
            .or_else(|| {
                self.held_stems()
                    .into_iter()
                    .find(|s| self.cancel_path(s).exists())
                    .map(|s| (s, "held"))
            })?;
        let src = self.cfg.queue_dir.join(format!("{stem}.{ext}"));
        let running = self.cfg.queue_dir.join(format!("{stem}.running"));
        if std::fs::rename(&src, &running).is_err() {
            return None;
        }
        if ext == "held" {
            hold::remove_hold(&self.cfg.queue_dir, &stem);
        }
        let t = std::fs::read_to_string(&running)
            .ok()
            .and_then(|x| job::parse(&stem, &x).ok())
            .map(|j| j.target);
        let id = if job::valid_id(&stem) {
            stem.clone()
        } else {
            "bad".into()
        };
        self.cancelled(&running, &id, t, true, now);
        self.finish_trial_if(&stem);
        // id が変な名前なら `finish` は `bad.cancelled` にするので、もとの止める札も消す
        let _ = std::fs::remove_file(self.cancel_path(&stem));
        Some((stem, Done::Cancelled))
    }

    fn inbox(&mut self, id: &str, t: Option<Target>, summary: &str, status: &str, now: i64) {
        match write_inbox(&self.cfg.inbox_dir, id, t, summary, status, now) {
            Ok(_) => self.log.line(&format!(
                "job={id} inbox=ok status={status} summary_chars={}",
                summary.chars().count()
            )),
            Err(e) => self
                .log
                .line(&format!("job={id} inbox=fail err={:?}", e.kind())),
        }
        self.report(id, t, summary, status, now);
        self.note(id, t, status, now);
    }

    /// ノートを置く（`notes_dir` があり、うまくいって答えの全文があるときだけ）
    fn note(&mut self, id: &str, t: Option<Target>, status: &str, now: i64) {
        let Some(dir) = self.cfg.notes_dir.clone() else {
            return;
        };
        if status != "done" {
            return;
        }
        let Some((_, title, Some(full), request)) =
            self.report_job.as_ref().filter(|(j, _, _, _)| j == id).cloned()
        else {
            return;
        };
        match write_note(&dir, &title, t, &request, &full, now) {
            Ok(_) => self.log.line(&format!(
                "job={id} note=ok body_chars={}",
                full.chars().count()
            )),
            Err(e) => self
                .log
                .line(&format!("job={id} note=fail err={:?}", e.kind())),
        }
    }

    /// 報告を置く（`report_dir` があるときだけ）。件名は札の件名（知らなければ頼む先）、
    /// 本文はうまくいったときだけ答えの全文、ほかは inbox と同じ一言
    fn report(&mut self, id: &str, t: Option<Target>, summary: &str, status: &str, now: i64) {
        let Some(dir) = self.cfg.report_dir.clone() else {
            return;
        };
        let cur = self.report_job.as_ref().filter(|(j, _, _, _)| j == id);
        let title = cur
            .map(|(_, title, _, _)| title.clone())
            .unwrap_or_else(|| t.map(Target::title).unwrap_or("作業の札").to_string());
        let body = match cur.and_then(|(_, _, full, _)| full.as_deref()) {
            Some(full) if status == "done" => full.to_string(),
            _ => summary.to_string(),
        };
        match write_report(&dir, id, &title, status, &body, now) {
            Ok(_) => self.log.line(&format!(
                "job={id} report=ok status={status} body_chars={}",
                body.chars().count()
            )),
            Err(e) => self
                .log
                .line(&format!("job={id} report=fail err={:?}", e.kind())),
        }
    }

    /// 報告に使う答えの全文を覚える（動かしている札のときだけ）
    fn keep_full(&mut self, id: &str, text: &str) {
        if let Some((j, _, full, _)) = self.report_job.as_mut() {
            if j == id {
                *full = Some(text.to_string());
            }
        }
    }

    /// 前の回が途中で止まった札（`.running`）を `.failed` にして一言置く。古い終わった札を消す
    pub fn recover(&mut self, now: i64) {
        let Ok(rd) = std::fs::read_dir(&self.cfg.queue_dir) else {
            return;
        };
        let holds_on = self.cfg.holds_enabled();
        for p in rd.flatten().map(|e| e.path()) {
            let (Some(stem), Some(ext)) = (
                p.file_stem().and_then(|s| s.to_str()).map(String::from),
                p.extension().and_then(|s| s.to_str()),
            ) else {
                continue;
            };
            if stem.starts_with('.') {
                continue;
            }
            match ext {
                "running" => {
                    let job = std::fs::read_to_string(&p)
                        .ok()
                        .and_then(|t| job::parse(&stem, &t).ok());
                    self.log.line(&format!("job={stem} event=stale-running"));
                    let (t, title) = job
                        .map(|j| (Some(j.target), short_title(&j.title)))
                        .unwrap_or((None, String::new()));
                    let s = if title.is_empty() {
                        "作業が途中で止まったよ。".to_string()
                    } else {
                        format!("「{title}」は途中で止まったよ。")
                    };
                    self.inbox(&stem, t, &s, "failed", now);
                    self.finish(&p, &stem, &Done::Failed);
                    let _ = std::fs::remove_dir_all(self.cfg.work_dir.join(&stem));
                }
                "held" => {
                    let old = std::fs::metadata(&p)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                        .is_some_and(|m| now - m.as_secs() as i64 > KEEP_FINISHED_S);
                    if old {
                        let _ = std::fs::remove_file(&p);
                        hold::remove_hold(&self.cfg.queue_dir, &stem);
                    } else if holds_on && hold::read_hold(&self.cfg.queue_dir, &stem).is_none() {
                        let job = std::fs::read_to_string(&p)
                            .ok()
                            .and_then(|t| job::parse(&stem, &t).ok());
                        self.log
                            .line(&format!("job={stem} event=held-no-hold reason=other"));
                        let (t, title) = job
                            .map(|j| (Some(j.target), short_title(&j.title)))
                            .unwrap_or((None, String::new()));
                        let s = if title.is_empty() {
                            "作業が途中で止まったよ。".to_string()
                        } else {
                            format!("「{title}」は途中で止まったよ。")
                        };
                        self.inbox(&stem, t, &s, "failed", now);
                        self.finish(&p, &stem, &Done::Failed);
                        hold::remove_hold(&self.cfg.queue_dir, &stem);
                    }
                }
                "done" | "failed" | "skipped" | "invalid" | "cancelled" => {
                    let old = std::fs::metadata(&p)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                        .is_some_and(|m| now - m.as_secs() as i64 > KEEP_FINISHED_S);
                    if old {
                        let _ = std::fs::remove_file(&p);
                        hold::remove_hold(&self.cfg.queue_dir, &stem);
                    }
                }
                _ => {}
            }
        }
        // 札の無くなった止める札（終わった後に届いたもの）を消す
        let Ok(rd) = std::fs::read_dir(&self.cfg.queue_dir) else {
            return;
        };
        for p in rd.flatten().map(|e| e.path()) {
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if stem.starts_with('.') || p.extension().and_then(|s| s.to_str()) != Some(CANCEL_EXT) {
                continue;
            }
            let q = &self.cfg.queue_dir;
            if !q.join(format!("{stem}.json")).exists()
                && !q.join(format!("{stem}.running")).exists()
                && !q.join(format!("{stem}.held")).exists()
            {
                self.log.line(&format!("job={stem} event=cancel-orphan"));
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    fn has_pending_or_running_agy_job(&self) -> bool {
        let Ok(rd) = std::fs::read_dir(&self.cfg.queue_dir) else {
            return false;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Some(stem) = name
                .strip_suffix(".json")
                .or_else(|| name.strip_suffix(".running"))
            else {
                continue;
            };
            let is_agy = std::fs::read_to_string(e.path())
                .ok()
                .and_then(|t| job::parse(stem, &t).ok())
                .is_some_and(|j| j.target == Target::Agy);
            if is_agy {
                return true;
            }
        }
        false
    }

    /// B17: 保留中の `.held` を `created` の古い順に見直し、理由が今は解けているものだけ `.json` に戻す
    pub fn release_held(&mut self, now: i64) {
        if !self.cfg.holds_enabled() {
            return;
        }
        if let Some(tid) = self.quota_trial_job.clone() {
            let q = &self.cfg.queue_dir;
            if !q.join(format!("{tid}.json")).exists() && !q.join(format!("{tid}.running")).exists()
            {
                self.quota_trial_job = None;
            }
        }
        let mut items: Vec<(i64, String, hold::HoldMeta)> = Vec::new();
        for stem in self.held_stems() {
            if let Some(meta) = hold::read_hold(&self.cfg.queue_dir, &stem) {
                items.push((meta.created, stem, meta));
            }
        }
        if items.is_empty() {
            return;
        }
        items.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));

        let mut quota_released = false;
        for (_, stem, meta) in items {
            let resolved = match meta.reason {
                hold::HoldReason::Quota => {
                    if quota_released
                        || self.quota_trial_job.is_some()
                        || meta.resume_after.is_some_and(|ra| now < ra)
                    {
                        false
                    } else if self.cfg.quota_enabled {
                        match hold::read_quota_state(&self.cfg.state_dir) {
                            hold::QuotaFile::Unreadable => false,
                            hold::QuotaFile::Valid(q) if now < q.resume_after => false,
                            hold::QuotaFile::Valid(_) => !self.has_pending_or_running_agy_job(),
                            hold::QuotaFile::Absent => true,
                        }
                    } else {
                        true
                    }
                }
                hold::HoldReason::SandboxUnverified => {
                    if self.needs_version_reprobe
                        || probe::read_stamp(&self.cfg.state_dir).is_none()
                    {
                        false
                    } else if self.cfg.sandbox_check {
                        match probe::verify_before_job(
                            &self.cfg,
                            self.agy_settings.as_deref(),
                            &self.sandbox_exec_bin,
                            self.probe_timing,
                        ) {
                            Ok(_) => true,
                            Err(probe::Item1Error::VersionMismatch) => {
                                self.needs_version_reprobe = true;
                                false
                            }
                            Err(_) => false,
                        }
                    } else {
                        true
                    }
                }
                hold::HoldReason::Credits => {
                    if self.cfg.state_dir.join(guard::CREDITS_STOP).exists() {
                        false
                    } else {
                        let p = guard::Policy {
                            credits_check: true,
                            permissions_check: false,
                            mode_flag: None,
                            allowed_rules: &[],
                            allowed_agent_modes: &[],
                            probe: false,
                            sandbox_ok_summary: None,
                        };
                        guard::check_settings(self.agy_settings.as_deref(), &p).is_ok()
                    }
                }
                hold::HoldReason::Permissions => {
                    let mode = if self.cfg.mode_required {
                        self.cfg
                            .agy_mode
                            .as_deref()
                            .filter(|m| !m.eq_ignore_ascii_case("auto"))
                    } else {
                        None
                    };
                    let stamp_summary = if self.cfg.sandbox_check {
                        probe::read_stamp(&self.cfg.state_dir).and_then(|s| s.settings_summary)
                    } else {
                        None
                    };
                    let p = guard::Policy {
                        credits_check: false,
                        permissions_check: true,
                        mode_flag: mode,
                        allowed_rules: &self.cfg.allowed_rules,
                        allowed_agent_modes: &self.cfg.allowed_agent_modes,
                        probe: false,
                        sandbox_ok_summary: stamp_summary.as_ref(),
                    };
                    guard::check_settings(self.agy_settings.as_deref(), &p).is_ok()
                }
                hold::HoldReason::ModeUnset => matches!(
                    self.cfg.agy_mode.as_deref(),
                    Some(m) if !m.trim().is_empty() && !m.eq_ignore_ascii_case("auto")
                ),
                hold::HoldReason::ToolViolation => {
                    !self.cfg.state_dir.join(result::TOOL_STOP).exists()
                }
                hold::HoldReason::Config => {
                    self.cfg.combo_errors().is_empty()
                        && meta.held_at < self.started_at
                        && !self.config_held_by_me.contains(&stem)
                }
                hold::HoldReason::State => guard::check_state_dir(&self.cfg.state_dir).is_ok(),
                hold::HoldReason::Window => {
                    if self.cfg.guard_enabled {
                        guard_time::quiet_block(
                            now,
                            &self.cfg.guard_quiet,
                            self.cfg.guard_margin_min,
                        )
                        .is_none()
                    } else {
                        true
                    }
                }
                hold::HoldReason::ModelWork => {
                    if self.cfg.guard_enabled {
                        !self.model_work_busy(now)
                    } else {
                        true
                    }
                }
            };
            if resolved {
                let from = self.cfg.queue_dir.join(format!("{stem}.held"));
                let to = self.cfg.queue_dir.join(format!("{stem}.json"));
                if std::fs::rename(&from, &to).is_ok() {
                    hold::remove_hold(&self.cfg.queue_dir, &stem);
                    self.log.line(&format!(
                        "job={stem} event=released why={}",
                        meta.reason.as_str()
                    ));
                    if meta.reason == hold::HoldReason::Quota {
                        quota_released = true;
                        self.quota_trial_job = Some(stem);
                    }
                }
            }
        }
    }

    /// 待っている札の名前（古い順 = 名前の順）
    pub fn pending(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.cfg.queue_dir)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().to_str().map(String::from))
                    .filter(|n| !n.starts_with('.') && n.ends_with(".json"))
                    .map(|n| n.trim_end_matches(".json").to_string())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    /// 待っている札を 1 件だけ動かす（無ければ None）。`now` は回数の上限を数える時刻
    pub fn step(&mut self, now: i64) -> Option<(String, Done)> {
        // 止める札のある待ちの札は、先に動かさずに片づける
        if let Some(x) = self.cancel_one_pending(now) {
            return Some(x);
        }
        if self.cfg.holds_enabled() {
            self.release_held(now);
        }
        let stem = self.pending().into_iter().next()?;
        let src = self.cfg.queue_dir.join(format!("{stem}.json"));
        let running = self.cfg.queue_dir.join(format!("{stem}.running"));
        // 拾う（名前を替える）。替えられなければ次の回に
        if std::fs::rename(&src, &running).is_err() {
            return None;
        }
        let too_big = std::fs::metadata(&running)
            .map(|m| m.len() > job::MAX_JOB_BYTES)
            .unwrap_or(true);
        let raw_text = if too_big {
            Err("大きすぎる".to_string())
        } else {
            std::fs::read_to_string(&running).map_err(|_| "読めない".to_string())
        };
        let created = raw_text.as_deref().map(job::parse_created).unwrap_or(0);
        let parsed = raw_text.and_then(|t| job::parse(&stem, &t));
        let id = if job::valid_id(&stem) {
            stem.clone()
        } else {
            "bad".to_string()
        };
        let job = match parsed {
            Ok(j) => j,
            Err(e) => {
                self.log.line(&format!("job={id} event=invalid why={e}"));
                self.inbox(
                    &id,
                    None,
                    "作業の札が読めなかったので、やめておいたよ。",
                    "failed",
                    now,
                );
                self.finish(&running, &stem, &Done::Invalid);
                return Some((stem, Done::Invalid));
            }
        };
        let d = self.run_job(&job, created, &running, now);
        Some((stem, d))
    }

    fn run_job(&mut self, job: &Job, created: i64, running: &Path, now: i64) -> Done {
        let id = job.id.clone();
        let t = job.target;
        let title = short_title(&job.title);
        self.report_job = Some((id.clone(), job.title.clone(), None, job.request.clone()));
        let cancel = self.cancel_path(&id);
        // 拾う間に止める札が届いた: 動かさない（回数にも数えない）
        if cancel.exists() {
            self.cancelled(running, &id, Some(t), true, now);
            return Done::Cancelled;
        }
        // B8: 時間の見張り（静かな時間帯 -> モデル作業の印の順。agy のみ、回数にも数えない）
        if t == Target::Agy && self.cfg.guard_enabled {
            if let Some(resume_after) =
                guard_time::quiet_block(now, &self.cfg.guard_quiet, self.cfg.guard_margin_min)
            {
                let detail = format!("resume_after={resume_after}");
                self.hold_reason(
                    running,
                    &id,
                    None,
                    &title,
                    hold::HoldReason::Window,
                    &detail,
                    created,
                    Some(resume_after),
                    now,
                );
                return Done::Held;
            }
            if self.model_work_busy(now) {
                self.hold_reason(
                    running,
                    &id,
                    None,
                    &title,
                    hold::HoldReason::ModelWork,
                    "marker",
                    created,
                    None,
                    now,
                );
                return Done::Held;
            }
        }
        // B7: 枠待ち中（now < resume_after、または .runner-quota が読めない）なら agy を動かさず回数にも数えない
        if t == Target::Agy && self.cfg.quota_enabled {
            match hold::read_quota_state(&self.cfg.state_dir) {
                hold::QuotaFile::Valid(q) if now < q.resume_after => {
                    let detail = format!("resume_after={}", q.resume_after);
                    self.hold_reason(
                        running,
                        &id,
                        None,
                        &title,
                        hold::HoldReason::Quota,
                        &detail,
                        created,
                        Some(q.resume_after),
                        now,
                    );
                    return Done::Held;
                }
                hold::QuotaFile::Unreadable => {
                    let resume_after = now.saturating_add(30 * 60);
                    let detail = format!("unreadable resume_after={resume_after}");
                    self.hold_reason(
                        running,
                        &id,
                        None,
                        &title,
                        hold::HoldReason::Quota,
                        &detail,
                        created,
                        Some(resume_after),
                        now,
                    );
                    return Done::Held;
                }
                hold::QuotaFile::Absent | hold::QuotaFile::Valid(_) => {}
            }
        }
        if self.cfg.state_shared() {
            let mut hist = read_shared_history(&self.cfg.state_dir, now);
            if hist.len() as u64 >= self.cfg.max_per_hour {
                self.log.line(&format!(
                    "job={id} target={} event=rate-limited runs_last_hour={} max_per_hour={}",
                    t.key(),
                    hist.len(),
                    self.cfg.max_per_hour
                ));
                let s = format!("今は1時間に頼める回数の上限だから、「{title}」はやめておいたよ。");
                self.inbox(&id, Some(t), &s, "failed", now);
                self.finish(running, &id, &Done::RateLimited);
                return Done::RateLimited;
            }
            hist.push(HistoryEntry {
                ts: now,
                source: SOURCE_LUNA.to_string(),
            });
            match guard::check_state_dir(&self.cfg.state_dir) {
                Ok(()) => {
                    if let Err(e) = write_shared_history(&self.cfg.state_dir, &hist) {
                        self.log
                            .line(&format!("job={id} history=fail err={:?}", e.kind()));
                    }
                }
                Err(_) => {
                    self.log
                        .line(&format!("job={id} history=fail err=state_dir"));
                }
            }
        } else {
            let mut hist = read_history(&self.cfg.queue_dir, now);
            if hist.len() as u64 >= self.cfg.max_per_hour {
                self.log.line(&format!(
                    "job={id} target={} event=rate-limited runs_last_hour={} max_per_hour={}",
                    t.key(),
                    hist.len(),
                    self.cfg.max_per_hour
                ));
                let s = format!("今は1時間に頼める回数の上限だから、「{title}」はやめておいたよ。");
                self.inbox(&id, Some(t), &s, "failed", now);
                self.finish(running, &id, &Done::RateLimited);
                return Done::RateLimited;
            }
            hist.push(now);
            if let Err(e) = write_history(&self.cfg.queue_dir, &hist) {
                self.log
                    .line(&format!("job={id} history=fail err={:?}", e.kind()));
            }
        }
        let work = self.cfg.work_dir.join(&id);
        let _ = std::fs::remove_dir_all(&work);
        if let Err(e) = make_private_dir(&work) {
            self.log
                .line(&format!("job={id} workdir=fail err={:?}", e.kind()));
            self.inbox(
                &id,
                Some(t),
                &format!("「{title}」はうまく始められなかったよ。"),
                "failed",
                now,
            );
            self.finish(running, &id, &Done::Failed);
            return Done::Failed;
        }
        let (job_owned, redacted_count) = if self.cfg.redact_enabled {
            let r = redact::redact(&job.request);
            let mut j = job.clone();
            j.request = r.text;
            (Some(j), Some(r.count))
        } else {
            (None, None)
        };
        let effective_job = job_owned.as_ref().unwrap_or(job);
        let agy_safety = t == Target::Agy && self.cfg.safety_on();
        let agy_stream = t == Target::Agy && self.cfg.agy_stream_result;
        let agy_stderr = t == Target::Agy && self.cfg.agy_stderr_classify;
        let agy_tool_watch = t == Target::Agy && self.cfg.tool_watch;
        let agy_guard = t == Target::Agy && self.cfg.guard_enabled;
        if t == Target::Agy {
            // B11: 新しい鍵の組み合わせの誤りがあるときは agy の札を動かさず保留（理由 `config`、鍵の名前だけ）。claude の札は今どおり
            let combo = self.cfg.combo_errors();
            if !combo.is_empty() {
                let r = guard::Refusal::Config(combo.join(" "));
                self.hold(running, &id, &work, &title, &r, created, now);
                return Done::Held;
            }
        }
        if agy_safety || agy_tool_watch {
            // 1. state_dir の確かめ（0700・シンボリックリンク不可・自分の所有）
            if let Err(r) = guard::check_state_dir(&self.cfg.state_dir) {
                self.hold(running, &id, &work, &title, &r, created, now);
                return Done::Held;
            }
        }
        if agy_safety {
            // 2. credits.stop があれば動かさない（消すのはオーナーだけ）
            if self.cfg.credits_check && self.cfg.state_dir.join(guard::CREDITS_STOP).exists() {
                let r = guard::Refusal::Credits("credits.stop がある".into());
                self.hold(running, &id, &work, &title, &r, created, now);
                return Done::Held;
            }
            // 3. mode_required がオンで agy.mode が未設定または auto なら保留
            if self.cfg.mode_required
                && !matches!(
                    self.cfg.agy_mode.as_deref(),
                    Some(m) if !m.eq_ignore_ascii_case("auto")
                )
            {
                self.hold(
                    running,
                    &id,
                    &work,
                    &title,
                    &guard::Refusal::ModeUnset,
                    created,
                    now,
                );
                return Done::Held;
            }
        }
        if agy_tool_watch && self.cfg.state_dir.join(result::TOOL_STOP).exists() {
            // tool.stop があれば動かさない（消すのはオーナーだけ）
            self.hold_reason(
                running,
                &id,
                Some(&work),
                &title,
                hold::HoldReason::ToolViolation,
                "tool.stop がある",
                created,
                None,
                now,
            );
            return Done::Held;
        }
        // 3b. B15.3 の 1（毎回）と sandbox-ok の確かめ（`safety.sandbox_check` がオンのときだけ）
        let mut sandbox_stamp: Option<probe::SandboxStamp> = None;
        if agy_safety && self.cfg.sandbox_check {
            match probe::verify_before_job(
                &self.cfg,
                self.agy_settings.as_deref(),
                &self.sandbox_exec_bin,
                self.probe_timing,
            ) {
                Ok(stamp) => sandbox_stamp = Some(stamp),
                Err(e) => {
                    if matches!(e, probe::Item1Error::VersionMismatch) {
                        self.needs_version_reprobe = true;
                    }
                    let r = guard::Refusal::SandboxUnverified(e.detail().to_string());
                    self.hold(running, &id, &work, &title, &r, created, now);
                    return Done::Held;
                }
            }
        }
        let stamp_summary: Option<guard::SettingsSummary> = sandbox_stamp
            .as_ref()
            .and_then(|s| s.settings_summary.clone());
        // 4. 引数の組み立てと確かめ
        let mode: Option<String> = if agy_safety && self.cfg.mode_required {
            self.cfg.agy_mode.clone()
        } else {
            None
        };
        let argv = if agy_safety || agy_stream {
            job::argv_with_options(
                effective_job,
                &work,
                self.cfg.timeout_s,
                mode.as_deref(),
                agy_stream,
            )
        } else {
            job::argv(effective_job, &work, self.cfg.timeout_s)
        };
        let bin = match t {
            Target::Claude => self.cfg.claude_bin.clone(),
            Target::Agy => self.cfg.agy_bin.clone(),
        };
        let argv_check = if agy_safety || agy_stream {
            job::check_argv_options(t, &argv, &work, mode.as_deref(), agy_stream)
        } else {
            job::check_argv(t, &argv, &work)
        };
        if let Err(e) = argv_check {
            self.log.line(&format!("job={id} event=refused why={e}"));
            let _ = std::fs::remove_dir_all(&work);
            self.inbox(
                &id,
                Some(t),
                &format!("「{title}」はうまく始められなかったよ。"),
                "failed",
                now,
            );
            self.finish(running, &id, &Done::Failed);
            return Done::Failed;
        }
        // 5. 動かす前の agy 設定ファイルの確かめ
        if agy_safety {
            let pre = {
                let p = self.policy(mode.as_deref(), stamp_summary.as_ref());
                guard::check_settings(self.agy_settings.as_deref(), &p)
            };
            if let Err(r) = pre {
                if matches!(r, guard::Refusal::Credits(_)) {
                    self.write_credits_stop(&id, now);
                }
                if matches!(r, guard::Refusal::SandboxUnverified(_)) {
                    probe::remove_stamp(&self.cfg.state_dir);
                }
                self.hold(running, &id, &work, &title, &r, created, now);
                return Done::Held;
            }
        }
        let redacted_suffix = match redacted_count {
            Some(n) => format!(" redacted={n}"),
            None => String::new(),
        };
        self.log.line(&format!(
            "job={id} target={} event=start request_chars={} timeout_s={}{redacted_suffix}",
            t.key(),
            effective_job.request.chars().count(),
            self.cfg.timeout_s
        ));
        // 6. 実行（安全の確かめまたは時間の見張りがオンの agy は 2 秒ごとに見張る）
        let run_opts = exec::RunOpts {
            stdout: if agy_stream {
                exec::StdoutMode::stream_default()
            } else {
                exec::StdoutMode::Text
            },
            capture_stderr: agy_stderr,
            ..Default::default()
        };
        let mut watch_refusal: Option<guard::Refusal> = None;
        let mut watch_window = false;
        let out = if agy_safety || agy_guard {
            let p = self.policy(mode.as_deref(), stamp_summary.as_ref());
            let watch_path = if agy_safety && (self.cfg.credits_check || self.cfg.permissions_check)
            {
                self.agy_settings.clone()
            } else {
                None
            };
            let mut watch = guard::Watch::new(watch_path);
            let clock = self.clock;
            let guard_quiet = self.cfg.guard_quiet.as_slice();
            let window_deadline = if agy_guard {
                guard_time::next_window_start(clock(), guard_quiet)
            } else {
                None
            };
            let mut cb = || {
                if agy_safety {
                    if let Some(r) = watch.changed_and_failed(&p) {
                        watch_refusal = Some(r);
                        return true;
                    }
                }
                if agy_guard {
                    let cur = clock();
                    if window_deadline.is_some_and(|d| cur >= d)
                        || guard_time::quiet_block(cur, guard_quiet, 0).is_some()
                    {
                        watch_window = true;
                        return true;
                    }
                }
                false
            };
            exec::run_with_opts(
                &bin,
                &argv,
                &work,
                Duration::from_secs(self.cfg.timeout_s),
                Duration::from_secs(self.cfg.kill_grace_s),
                Some(&cancel),
                &mut cb,
                Duration::from_secs(2),
                run_opts,
            )
        } else if agy_stream || agy_stderr {
            exec::run_with_opts(
                &bin,
                &argv,
                &work,
                Duration::from_secs(self.cfg.timeout_s),
                Duration::from_secs(self.cfg.kill_grace_s),
                Some(&cancel),
                &mut || false,
                Duration::from_secs(2),
                run_opts,
            )
        } else {
            exec::run(
                &bin,
                &argv,
                &work,
                Duration::from_secs(self.cfg.timeout_s),
                Duration::from_secs(self.cfg.kill_grace_s),
                Some(&cancel),
            )
        };
        let _ = std::fs::remove_dir_all(&work);
        // 7. 終わったあとにもう一度だけ確かめ、途中またはあとで落ちたら出力は丸ごと捨てる
        let post_refusal = if agy_safety && watch_refusal.is_none() {
            let p = self.policy(mode.as_deref(), stamp_summary.as_ref());
            guard::check_settings(self.agy_settings.as_deref(), &p).err()
        } else {
            None
        };
        if let Some(r) = watch_refusal.or(post_refusal) {
            let ts = unix_now().max(now);
            if matches!(r, guard::Refusal::Credits(_)) {
                self.write_credits_stop(&id, ts);
            }
            if matches!(r, guard::Refusal::SandboxUnverified(_)) {
                probe::remove_stamp(&self.cfg.state_dir);
            }
            self.log.line(&format!(
                "job={id} target={} event=end result=failed exit=- elapsed_ms={} result_chars=0 timeout=false guard={} detail={}",
                t.key(),
                out.elapsed_ms,
                r.reason(),
                r.detail()
            ));
            let s = format!("「{title}」は止めたよ。今は頼めないよ。");
            self.inbox(&id, Some(t), &s, "failed", ts);
            self.finish_ran(running, &id, t, &Done::Failed);
            return Done::Failed;
        }
        if watch_window {
            let ts = (self.clock)().max(now);
            self.log.line(&format!(
                "job={id} target={} event=end result=failed reason=window exit=- elapsed_ms={} result_chars=0 timeout=false",
                t.key(),
                out.elapsed_ms
            ));
            let s = format!("「{title}」は静かな時間に入ったので止めたよ。");
            self.inbox(&id, Some(t), &s, "failed", ts);
            self.finish_ran(running, &id, t, &Done::Failed);
            return Done::Failed;
        }
        if agy_stream {
            return self.finish_stream_job(
                running,
                &cancel,
                &id,
                &title,
                &out,
                agy_stderr,
                agy_tool_watch,
                created,
                now,
            );
        }
        let summary = summarize(&out.stdout);
        self.keep_full(&id, &out.stdout);
        let (d, s, status, code) = match out.end {
            End::Ok if !summary.is_empty() => (Done::Ok, summary.clone(), "done", Some(0)),
            End::Ok => (
                Done::Failed,
                format!("「{title}」は終わったけど、答えが空だったよ。"),
                "failed",
                Some(0),
            ),
            End::Cancelled => (
                Done::Cancelled,
                CANCELLED_SUMMARY.into(),
                CANCELLED_STATUS,
                None,
            ),
            End::Stopped => (
                Done::Failed,
                format!("「{title}」は止めたよ。今は頼めないよ。"),
                "failed",
                None,
            ),
            End::TimedOut => (
                Done::TimedOut,
                format!("「{title}」は時間がかかりすぎたので止めたよ。"),
                "failed",
                None,
            ),
            End::Failed(c) => (
                Done::Failed,
                format!("「{title}」はうまくいかなかったよ。"),
                "failed",
                c,
            ),
            End::StreamTooLarge => (
                Done::Failed,
                format!("「{title}」はうまくいかなかったよ。"),
                "failed",
                None,
            ),
            End::SpawnFailed => (
                Done::Failed,
                format!("「{title}」はうまく始められなかったよ。"),
                "failed",
                None,
            ),
        };
        self.log.line(&format!(
            "job={id} target={} event=end result={} exit={} elapsed_ms={} result_chars={} timeout={}",
            t.key(),
            d.suffix(),
            code.map(|c| c.to_string()).unwrap_or_else(|| "-".into()),
            out.elapsed_ms,
            summary.chars().count(),
            out.end == End::TimedOut
        ));
        self.inbox(&id, Some(t), &s, status, unix_now().max(now));
        self.finish_ran(running, &id, t, &d);
        if d == Done::Cancelled {
            let _ = std::fs::remove_file(&cancel);
        }
        d
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_stream_job(
        &mut self,
        running: &Path,
        cancel: &Path,
        id: &str,
        title: &str,
        out: &exec::Outcome,
        agy_stderr: bool,
        agy_tool_watch: bool,
        created: i64,
        now: i64,
    ) -> Done {
        let ts = unix_now().max(now);
        match out.end {
            End::Cancelled | End::Stopped | End::TimedOut | End::SpawnFailed => {
                let (d, s, status) = match out.end {
                    End::Cancelled => (
                        Done::Cancelled,
                        CANCELLED_SUMMARY.to_string(),
                        CANCELLED_STATUS,
                    ),
                    End::Stopped => (
                        Done::Failed,
                        format!("「{title}」は止めたよ。今は頼めないよ。"),
                        "failed",
                    ),
                    End::TimedOut => (
                        Done::TimedOut,
                        format!("「{title}」は時間がかかりすぎたので止めたよ。"),
                        "failed",
                    ),
                    End::SpawnFailed => (
                        Done::Failed,
                        format!("「{title}」はうまく始められなかったよ。"),
                        "failed",
                    ),
                    _ => unreachable!(),
                };
                self.log.line(&format!(
                    "job={id} target=agy event=end result={} exit=- elapsed_ms={} result_chars=0 timeout={}",
                    d.suffix(),
                    out.elapsed_ms,
                    out.end == End::TimedOut
                ));
                self.inbox(id, Some(Target::Agy), &s, status, ts);
                self.finish_ran(running, id, Target::Agy, &d);
                if d == Done::Cancelled {
                    let _ = std::fs::remove_file(cancel);
                }
                return d;
            }
            End::StreamTooLarge => {
                self.log.line(&format!(
                    "job={id} target=agy event=end result=failed reason=other exit=- elapsed_ms={} result_chars=0 timeout=false stream_overflow=true",
                    out.elapsed_ms
                ));
                let s = format!("「{title}」はうまくいかなかったよ。");
                self.inbox(id, Some(Target::Agy), &s, "failed", ts);
                self.finish_ran(running, id, Target::Agy, &Done::Failed);
                return Done::Failed;
            }
            End::Ok | End::Failed(_) => {}
        }

        let fallback = result::StreamSummary::default();
        let stream = out.stream.as_ref().unwrap_or(&fallback);
        if !stream.init_seen {
            self.log.line(&format!(
                "job={id} target=agy event=stream detail=init 無し"
            ));
        }
        let exit_ok = out.end == End::Ok;
        let code = match out.end {
            End::Ok => Some(0),
            End::Failed(c) => c,
            _ => None,
        };
        let code_str = code.map(|c| c.to_string()).unwrap_or_else(|| "-".into());
        let stderr_slice = if agy_stderr {
            Some(out.stderr.as_str())
        } else {
            None
        };
        let quota_pats = if self.cfg.quota_enabled {
            Some(self.cfg.quota_patterns.as_slice())
        } else {
            None
        };
        let verdict = result::classify_with_quota_patterns(
            stream,
            exit_ok,
            stderr_slice,
            agy_tool_watch,
            &self.cfg.known_tools,
            quota_pats,
        );
        match verdict {
            result::Verdict::Success { response } => {
                let summary = summarize(&response);
                self.keep_full(id, &response);
                let (d, s, status) = if !summary.is_empty() {
                    (Done::Ok, summary.clone(), "done")
                } else {
                    (
                        Done::Failed,
                        format!("「{title}」は終わったけど、答えが空だったよ。"),
                        "failed",
                    )
                };
                self.log.line(&format!(
                    "job={id} target=agy event=end result={} exit={code_str} elapsed_ms={} result_chars={} timeout=false",
                    d.suffix(),
                    out.elapsed_ms,
                    summary.chars().count()
                ));
                self.inbox(id, Some(Target::Agy), &s, status, ts);
                self.finish_ran(running, id, Target::Agy, &d);
                d
            }
            result::Verdict::Quota => {
                if self.cfg.quota_enabled {
                    let err_text = stream
                        .result
                        .as_ref()
                        .and_then(|r| r.error.as_deref())
                        .unwrap_or("");
                    let reset_secs = result::parse_resets_in(err_text)
                        .or_else(|| stderr_slice.and_then(result::parse_resets_in));
                    let level = match hold::read_quota_state(&self.cfg.state_dir) {
                        hold::QuotaFile::Absent => 0,
                        hold::QuotaFile::Valid(q) => q.level.saturating_add(1),
                        hold::QuotaFile::Unreadable => 1,
                    };
                    let wait_secs: i64 = match reset_secs {
                        Some(s) => (s as i64).saturating_add(300),
                        None => {
                            let idx = level.min(self.cfg.quota_backoff_min.len().saturating_sub(1));
                            let mins = self.cfg.quota_backoff_min.get(idx).copied().unwrap_or(30);
                            (mins as i64).saturating_mul(60)
                        }
                    };
                    let resume_after = now.saturating_add(wait_secs);
                    let qstate = hold::QuotaState {
                        entered: now,
                        resume_after,
                        level,
                    };
                    let write_ok = guard::check_state_dir(&self.cfg.state_dir).is_ok()
                        && hold::write_quota_state(&self.cfg.state_dir, &qstate).is_ok();
                    if !write_ok {
                        self.log
                            .line(&format!("job={id} target=agy event=quota-state-write-fail"));
                    }
                    self.log.line(&format!(
                        "job={id} target=agy event=end result=held reason=quota exit={code_str} elapsed_ms={} result_chars=0 timeout=false level={level} resume_after={resume_after}",
                        out.elapsed_ms
                    ));
                    let detail = format!("level={level} resume_after={resume_after}");
                    self.hold_reason(
                        running,
                        id,
                        None,
                        title,
                        hold::HoldReason::Quota,
                        &detail,
                        created,
                        Some(resume_after),
                        now,
                    );
                    Done::Held
                } else {
                    self.log.line(&format!(
                        "job={id} target=agy event=end result=failed reason=quota exit={code_str} elapsed_ms={} result_chars=0 timeout=false",
                        out.elapsed_ms
                    ));
                    self.inbox(id, Some(Target::Agy), result::QUOTA_SUMMARY, "failed", ts);
                    self.finish(running, id, &Done::Failed);
                    Done::Failed
                }
            }
            result::Verdict::Auth => {
                self.log.line(&format!(
                    "job={id} target=agy event=end result=failed reason=auth exit={code_str} elapsed_ms={} result_chars=0 timeout=false",
                    out.elapsed_ms
                ));
                self.inbox(id, Some(Target::Agy), result::AUTH_SUMMARY, "failed", ts);
                self.finish_ran(running, id, Target::Agy, &Done::Failed);
                Done::Failed
            }
            result::Verdict::ToolViolation(v) => {
                self.write_tool_stop(id, ts);
                self.log.line(&format!(
                    "job={id} target=agy event=end result=failed reason=tool_violation exit={code_str} elapsed_ms={} result_chars=0 timeout=false tools={} outside_path={} web={} unknown={} overflow={} named={}",
                    out.elapsed_ms,
                    v.total_tools,
                    v.outside_path,
                    v.web_or_browser,
                    v.unknown,
                    v.overflow,
                    v.has_named_tool
                ));
                let s = format!("「{title}」はうまくいかなかったよ。");
                self.inbox(id, Some(Target::Agy), &s, "failed", ts);
                self.finish_ran(running, id, Target::Agy, &Done::Failed);
                Done::Failed
            }
            result::Verdict::Other(_) => {
                self.log.line(&format!(
                    "job={id} target=agy event=end result=failed reason=other exit={code_str} elapsed_ms={} result_chars=0 timeout=false too_long={} unreadable={} results={} overflow={}",
                    out.elapsed_ms,
                    stream.too_long_lines,
                    stream.unreadable_lines,
                    stream.result_count,
                    stream.stream_overflow
                ));
                let s = format!("「{title}」はうまくいかなかったよ。");
                self.inbox(id, Some(Target::Agy), &s, "failed", ts);
                self.finish_ran(running, id, Target::Agy, &Done::Failed);
                Done::Failed
            }
        }
    }

    /// 待っている札をすべて順に動かす（`--once`・試験用）
    pub fn drain(&mut self) -> Vec<(String, Done)> {
        let mut v = Vec::new();
        while let Some(x) = self.step((self.clock)()) {
            v.push(x);
        }
        v
    }
}

/// 0700 の場所を作る（あれば締める）
pub fn make_private_dir(d: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(d)?;
    std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_name_drops_awkward_chars() {
        assert_eq!(note_name("PR #12 を見て: a/b?"), "PR 12 を見て ab");
        assert_eq!(note_name(" ..[[]] "), "調べもの");
        assert_eq!(note_name(&"あ".repeat(50)).chars().count(), 40);
    }

    #[test]
    fn local_time_is_a_real_date() {
        let (y, mo, d, h, mi) = local_ymdhm(1_795_282_988);
        assert!(y == 2026 && mo == 11 && (21..=22).contains(&d) && h < 24 && mi < 60);
    }

    #[test]
    fn iso_utc_known_values() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_763_190_000), "2025-11-15T07:00:00Z");
        assert_eq!(iso_utc(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn summarize_strips_markup_and_truncates() {
        let s = summarize("## 結果\n\n- **晴れ**です。\n詳しくは https://example.com/x を見てね。");
        assert_eq!(s, "結果 晴れです。 詳しくは を見てね。");
        let long = "あ".repeat(500);
        assert_eq!(summarize(&long).chars().count(), SUMMARY_CHARS);
        assert_eq!(summarize("   \n "), "");
    }

    #[test]
    fn shared_history_reads_multi_source_and_legacy_numeric_lines() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("dc-shared-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = 1_763_190_000_i64;
        std::fs::write(
            dir.join(HISTORY_NAME),
            format!(
                "{} shinano\n{}\n{} luna\n{} old\n{} future\nbad line\n{} a b\n",
                now - 100,
                now - 200,
                now - 300,
                now - 3600,
                now + 1,
                now - 50
            ),
        )
        .unwrap();
        let entries = read_shared_history(&dir, now);
        assert_eq!(
            entries,
            vec![
                HistoryEntry {
                    ts: now - 100,
                    source: "shinano".into(),
                },
                HistoryEntry {
                    ts: now - 200,
                    source: SOURCE_LUNA.into(),
                },
                HistoryEntry {
                    ts: now - 300,
                    source: SOURCE_LUNA.into(),
                },
            ]
        );
        write_shared_history(&dir, &entries).unwrap();
        let mode = std::fs::metadata(dir.join(HISTORY_NAME))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(read_shared_history(&dir, now), entries);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
