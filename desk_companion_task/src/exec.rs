//! r158: CLI を 1 回動かす。作業の子を cwd にし、環境は決めた名前だけ渡す（秘密の入りうる変数は渡さない）。
//! 自分の process group で動かし、時間を過ぎたら（`timeout` が 0 でないとき）、または止める札（`cancel` のファイル。
//! 声や打った文の「さっきの依頼やめて」で本体が置く）が現れたら、group ごと SIGTERM、`grace` 待っても残れば SIGKILL
//! （`timeout` のコマンドは使わない。macOS には無いことがある）。`timeout` が 0 なら時間では止めない（CLI が終わるか、
//! 止める札まで待つ）。標準出力は `MAX_STDOUT` バイトまでだけ持つ（記録には書かない）。
use crate::result::{ingest_line_with_probe, StreamSummary};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 持つ標準出力の上限（バイト。これより後は読み捨てる。`StdoutMode::Text` のとき）
pub const MAX_STDOUT: usize = 64 * 1024;
/// 分類のために持つ標準エラーの上限（バイト。`capture_stderr` が true のとき）
pub const MAX_STDERR: usize = 4 * 1024;
/// stream-json の 1 行の上限（バイト。超えたら次の改行まで読み捨てる）
pub const MAX_LINE: usize = 1024 * 1024;
/// stream-json の全体の読みの上限（バイト。超えたら group ごと止める）
pub const MAX_STREAM: usize = 32 * 1024 * 1024;
/// CLI に渡す環境変数（ほかは渡さない）
pub const ENV_KEEP: &[&str] = &[
    "HOME", "USER", "LOGNAME", "PATH", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "SHELL",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// 0 で終わった
    Ok,
    /// 0 でない値で終わった・シグナルで止まった
    Failed(Option<i32>),
    /// 時間を過ぎたので止めた
    TimedOut,
    /// 止める札があったので止めた
    Cancelled,
    /// 見張りで止めた
    Stopped,
    /// stream-json の合計が `MAX_STREAM` を超えたので止めた
    StreamTooLarge,
    /// 動かせなかった（プログラムが無いなど）
    SpawnFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StdoutMode {
    /// 既定: 先頭 `MAX_STDOUT`（64 KiB）だけを残す
    #[default]
    Text,
    /// `agy.stream_result`: NDJSON を 8 KiB ごとに 1 行ずつ読む
    Stream { max_line: usize, max_stream: usize },
}

impl StdoutMode {
    pub const fn stream_default() -> Self {
        Self::Stream {
            max_line: MAX_LINE,
            max_stream: MAX_STREAM,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunOpts {
    pub stdout: StdoutMode,
    /// true なら stderr をパイプで先頭 `MAX_STDERR`（4 KiB）だけ持つ。false なら `Stdio::null()`
    pub capture_stderr: bool,
    /// 起動時の確かめ（B15.3 の 2 の (5)）の run だけで指定するコマンド鍵の名前（本番は `None`）
    pub probe_command_key: Option<String>,
    /// true のときは通常終了でも `waitid(WNOWAIT)` で見て回収前に group 全体へ SIGKILL を送る（孫の残留を防ぐ）
    pub kill_group_on_exit: bool,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub end: End,
    pub stdout: String,
    pub stderr: String,
    pub stream: Option<StreamSummary>,
    pub elapsed_ms: u64,
}

/// 8 KiB ごとに NDJSON の行を読み分ける（B15.5）
pub struct StreamReader {
    work_dir: PathBuf,
    work_canon: Option<PathBuf>,
    max_line: usize,
    max_stream: usize,
    probe_command_key: Option<String>,
    total_bytes: usize,
    line_buf: Vec<u8>,
    skipping_long: bool,
    pub summary: StreamSummary,
}

impl StreamReader {
    pub fn new(
        work_dir: PathBuf,
        work_canon: Option<PathBuf>,
        max_line: usize,
        max_stream: usize,
    ) -> Self {
        Self::new_with_probe(work_dir, work_canon, max_line, max_stream, None)
    }

    pub fn new_with_probe(
        work_dir: PathBuf,
        work_canon: Option<PathBuf>,
        max_line: usize,
        max_stream: usize,
        probe_command_key: Option<String>,
    ) -> Self {
        Self {
            work_dir,
            work_canon,
            max_line,
            max_stream,
            probe_command_key,
            total_bytes: 0,
            line_buf: Vec::new(),
            skipping_long: false,
            summary: StreamSummary::default(),
        }
    }

    /// 1 塊のバイト列を読む。合計が `max_stream` を超えたら false を返す
    pub fn push_chunk(&mut self, chunk: &[u8]) -> bool {
        self.total_bytes = self.total_bytes.saturating_add(chunk.len());
        if self.total_bytes > self.max_stream {
            self.summary.stream_overflow = true;
            return false;
        }
        let mut slice = chunk;
        while !slice.is_empty() {
            if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
                let part = &slice[..pos];
                if self.skipping_long {
                    self.skipping_long = false;
                } else if self.line_buf.len() + part.len() > self.max_line {
                    self.line_buf.clear();
                    self.summary.too_long_lines += 1;
                } else {
                    self.line_buf.extend_from_slice(part);
                    ingest_line_with_probe(
                        &mut self.summary,
                        &self.line_buf,
                        &self.work_dir,
                        self.work_canon.as_deref(),
                        self.probe_command_key.as_deref(),
                    );
                    self.line_buf.clear();
                }
                slice = &slice[pos + 1..];
            } else {
                if !self.skipping_long {
                    if self.line_buf.len() + slice.len() > self.max_line {
                        self.line_buf.clear();
                        self.skipping_long = true;
                        self.summary.too_long_lines += 1;
                    } else {
                        self.line_buf.extend_from_slice(slice);
                    }
                }
                break;
            }
        }
        true
    }

    /// 終わりの改行が無い切れ端も 1 行として読んでまとめを返す
    pub fn finish(mut self) -> StreamSummary {
        if !self.summary.stream_overflow && !self.skipping_long && !self.line_buf.is_empty() {
            ingest_line_with_probe(
                &mut self.summary,
                &self.line_buf,
                &self.work_dir,
                self.work_canon.as_deref(),
                self.probe_command_key.as_deref(),
            );
            self.line_buf.clear();
        }
        self.summary
    }

    /// `Read` から 8 KiB ずつ EOF（または `max_stream` 超過）まで読む
    pub fn read_all<R: Read>(
        reader: R,
        work_dir: PathBuf,
        work_canon: Option<PathBuf>,
        max_line: usize,
        max_stream: usize,
        overflow: Option<&AtomicBool>,
    ) -> StreamSummary {
        Self::read_all_with_probe(
            reader, work_dir, work_canon, max_line, max_stream, overflow, None,
        )
    }

    /// `Read` から 8 KiB ずつ読む（起動時の確かめ用のコマンド鍵指定つき）
    pub fn read_all_with_probe<R: Read>(
        mut reader: R,
        work_dir: PathBuf,
        work_canon: Option<PathBuf>,
        max_line: usize,
        max_stream: usize,
        overflow: Option<&AtomicBool>,
        probe_command_key: Option<String>,
    ) -> StreamSummary {
        let mut sr = Self::new_with_probe(
            work_dir,
            work_canon,
            max_line,
            max_stream,
            probe_command_key,
        );
        let mut buf = [0u8; 8192];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            if !sr.push_chunk(&buf[..n]) {
                if let Some(flag) = overflow {
                    flag.store(true, Ordering::SeqCst);
                }
                break;
            }
        }
        sr.finish()
    }
}

enum StdoutResult {
    Text(Vec<u8>),
    Stream(StreamSummary),
}

pub(crate) fn signal_group(pgid: i32, sig: i32) {
    if pgid > 0 {
        // SAFETY: killpg はただのシステムコール。pgid は自分が作った子の group
        unsafe {
            libc::killpg(pgid, sig);
        }
    }
}

/// 子がもう終わったか（回収はまだしない。回収すると pgid が別の処理に使い回されうるため）
pub(crate) fn child_exited_no_reap(pid: u32) -> bool {
    // SAFETY: zeroed の siginfo_t を渡して waitid を呼ぶだけ。WNOWAIT なので子は回収されない
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if rc == 0 {
        // 終わっていれば si_signo に SIGCHLD が入る（まだなら 0 のまま）
        info.si_signo != 0
    } else {
        std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD)
    }
}

/// 1 回動かす（見張り・出力モード指定付き）。`every` ごとに `watch()` を呼び、true なら止めて `End::Stopped` を返す
#[allow(clippy::too_many_arguments)]
pub fn run_with_opts(
    bin: &Path,
    argv: &[String],
    cwd: &Path,
    timeout: Duration,
    grace: Duration,
    cancel: Option<&Path>,
    watch: &mut dyn FnMut() -> bool,
    every: Duration,
    opts: RunOpts,
) -> Outcome {
    use std::os::unix::process::CommandExt;
    let t0 = Instant::now();
    let mut cmd = Command::new(bin);
    cmd.args(argv)
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if opts.capture_stderr {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .process_group(0);
    for k in ENV_KEEP {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd.env("NO_COLOR", "1");
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            return Outcome {
                end: End::SpawnFailed,
                stdout: String::new(),
                stderr: String::new(),
                stream: None,
                elapsed_ms: t0.elapsed().as_millis() as u64,
            }
        }
    };
    let pid = child.id();
    let pgid = pid as i32;
    let stream_overflow = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut out) = child.stdout.take() {
        match opts.stdout {
            StdoutMode::Text => {
                std::thread::spawn(move || {
                    let mut kept = Vec::new();
                    let mut buf = [0u8; 8192];
                    while let Ok(n) = out.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let room = MAX_STDOUT.saturating_sub(kept.len());
                        kept.extend_from_slice(&buf[..n.min(room)]);
                    }
                    let _ = tx.send(StdoutResult::Text(kept));
                });
            }
            StdoutMode::Stream {
                max_line,
                max_stream,
            } => {
                let overflow_flag = Arc::clone(&stream_overflow);
                let work_dir = cwd.to_path_buf();
                let work_canon = cwd.canonicalize().ok();
                let probe_key = opts.probe_command_key.clone();
                std::thread::spawn(move || {
                    let s = StreamReader::read_all_with_probe(
                        out,
                        work_dir,
                        work_canon,
                        max_line,
                        max_stream,
                        Some(&overflow_flag),
                        probe_key,
                    );
                    let _ = tx.send(StdoutResult::Stream(s));
                });
            }
        }
    }
    let err_rx = if opts.capture_stderr {
        child.stderr.take().map(|mut err| {
            let (etx, erx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut kept = Vec::new();
                let mut buf = [0u8; 8192];
                while let Ok(n) = err.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let room = MAX_STDERR.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
                let _ = etx.send(kept);
            });
            erx
        })
    } else {
        None
    };
    let mut stopped: Option<End> = None;
    let mut last_watch = Instant::now();
    let status = loop {
        if stream_overflow.load(Ordering::SeqCst) {
            stopped = Some(End::StreamTooLarge);
        } else {
            if opts.kill_group_on_exit {
                // 回収せず waitid(WNOWAIT) で終了を見届け、先に group 全体へ SIGKILL を送ってから 1 回だけ回収する
                if child_exited_no_reap(pid) {
                    signal_group(pgid, libc::SIGKILL);
                    break child.wait().ok();
                }
            } else {
                match child.try_wait() {
                    Ok(Some(s)) => break Some(s),
                    Ok(None) => {}
                    Err(_) => break None,
                }
            }
            if cancel.is_some_and(Path::exists) {
                stopped = Some(End::Cancelled);
            } else if !timeout.is_zero() && t0.elapsed() >= timeout {
                stopped = Some(End::TimedOut);
            } else if last_watch.elapsed() >= every {
                last_watch = Instant::now();
                if watch() {
                    stopped = Some(End::Stopped);
                }
            }
        }
        if stopped.is_some() {
            // まだ回収していない子の group に SIGTERM を送る。
            // 待ちの間は waitid(WNOWAIT) で子の終了だけを見る（回収すると pgid が別の処理に使い回されうるため）。
            // 子が終わるか grace を過ぎたら、TERM を無視した孫まで落とすため group ごと SIGKILL してから回収する
            signal_group(pgid, libc::SIGTERM);
            let t1 = Instant::now();
            while !child_exited_no_reap(pid) && t1.elapsed() < grace {
                std::thread::sleep(Duration::from_millis(50));
            }
            signal_group(pgid, libc::SIGKILL);
            let _ = child.kill();
            break child.wait().ok();
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // group へのシグナルは、子をまだ回収していない間だけ送る（回収した後は pgid が別のものに使われうるため）。
    // 子の子が出力を開いたまま残っても、読みは 2 秒で諦める
    let (stdout, stream) = match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(StdoutResult::Text(bytes)) => (String::from_utf8_lossy(&bytes).into_owned(), None),
        Ok(StdoutResult::Stream(s)) => (String::new(), Some(s)),
        Err(_) => match opts.stdout {
            StdoutMode::Text => (String::new(), None),
            StdoutMode::Stream { .. } => (
                String::new(),
                Some(StreamSummary::with_overflow(
                    stream_overflow.load(Ordering::SeqCst),
                )),
            ),
        },
    };
    let stderr = match err_rx {
        Some(erx) => {
            let bytes = erx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        None => String::new(),
    };
    let overflowed = stream.as_ref().is_some_and(|s| s.stream_overflow);
    let end = stopped.unwrap_or_else(|| {
        if overflowed {
            End::StreamTooLarge
        } else {
            match status {
                Some(s) if s.success() => End::Ok,
                Some(s) => End::Failed(s.code()),
                None => End::Failed(None),
            }
        }
    });
    Outcome {
        end,
        stdout,
        stderr,
        stream,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    }
}

/// 1 回動かす（見張り付き）。`every` ごとに `watch()` を呼び、true なら止めて `End::Stopped` を返す
#[allow(clippy::too_many_arguments)]
pub fn run_watched(
    bin: &Path,
    argv: &[String],
    cwd: &Path,
    timeout: Duration,
    grace: Duration,
    cancel: Option<&Path>,
    watch: &mut dyn FnMut() -> bool,
    every: Duration,
) -> Outcome {
    run_with_opts(
        bin,
        argv,
        cwd,
        timeout,
        grace,
        cancel,
        watch,
        every,
        RunOpts::default(),
    )
}

/// 1 回動かす。`timeout` が `Duration::ZERO` なら時間の上限なし。`cancel` のファイルがあれば（50 ms ごとに見る）止める
pub fn run(
    bin: &Path,
    argv: &[String],
    cwd: &Path,
    timeout: Duration,
    grace: Duration,
    cancel: Option<&Path>,
) -> Outcome {
    run_watched(
        bin,
        argv,
        cwd,
        timeout,
        grace,
        cancel,
        &mut || false,
        Duration::from_secs(2),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "dc-exec-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn script(&self, name: &str, body: &str) -> PathBuf {
            let p = self.0.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn watch_stops_sleeping_child_well_before_completion() {
        let t = Tmp::new("watch-stop");
        let bin = t.script("sleep5.sh", "sleep 5\necho late");
        let t0 = Instant::now();
        let mut ticks = 0u32;
        let out = run_watched(
            &bin,
            &[],
            &t.0,
            Duration::ZERO,
            Duration::from_secs(2),
            None,
            &mut || {
                ticks += 1;
                ticks >= 2
            },
            Duration::from_secs(1),
        );
        assert_eq!(out.end, End::Stopped);
        assert!(t0.elapsed() < Duration::from_secs(4), "{:?}", t0.elapsed());
    }

    #[test]
    fn stop_kills_grandchild_that_ignores_term_even_when_parent_exits_fast() {
        let t = Tmp::new("grandchild");
        let pidfile = t.0.join("gpid");
        let bin = t.script(
            "gc.sh",
            &format!(
                "/bin/sh -c 'trap \"\" TERM; echo $$ > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; sleep 30' _ '{}' &\ntrap 'exit 0' TERM\nsleep 30 &\nwait",
                pidfile.display()
            ),
        );
        let t0 = Instant::now();
        let out = run_watched(
            &bin,
            &[],
            &t.0,
            Duration::ZERO,
            Duration::from_secs(5),
            None,
            &mut || pidfile.exists(),
            Duration::from_millis(100),
        );
        assert_eq!(out.end, End::Stopped);
        assert!(t0.elapsed() < Duration::from_secs(4), "{:?}", t0.elapsed());
        let gpid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let wait_t = Instant::now();
        let mut gone = false;
        while wait_t.elapsed() < Duration::from_secs(2) {
            if unsafe { libc::kill(gpid, 0) } != 0 {
                gone = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(gone, "TERM を無視する孫（pid {gpid}）も SIGKILL で止まる");
    }

    #[test]
    fn stream_reader_too_long_line_and_max_stream_counter() {
        let mut sr = StreamReader::new(PathBuf::from("/w/ta-1"), None, 32, 1024);
        // 32 バイトを超える行を 2 塊に分けて渡しても箱は伸ばさず 1 件だけ数える
        assert!(sr.push_chunk(b"{\"event\":\"text_delta\","));
        assert!(sr.push_chunk(b"\"delta\":\"012345678901234567890123456789\"}\n"));
        assert!(sr.push_chunk(b"{\"event\":\"init\"}\n"));
        let s = sr.finish();
        assert_eq!(s.too_long_lines, 1);
        assert!(s.init_seen);
        assert!(!s.stream_overflow);

        // max_stream 超過で false を返し overflow に印が付く
        let mut sr2 = StreamReader::new(PathBuf::from("/w/ta-1"), None, 1024, 64);
        assert!(sr2.push_chunk(&[b'a'; 40]));
        assert!(!sr2.push_chunk(&[b'a'; 30]));
        assert!(sr2.finish().stream_overflow);
    }

    #[test]
    fn stream_overflow_stops_noisy_child_group() {
        let t = Tmp::new("stream-overflow");
        let bin = t.script(
            "noisy.sh",
            "while true; do printf '{\"event\":\"text_delta\",\"delta\":\"0123456789abcdef0123456789abcdef\"}\\n'; done",
        );
        let t0 = Instant::now();
        let out = run_with_opts(
            &bin,
            &[],
            &t.0,
            Duration::from_secs(10),
            Duration::from_secs(1),
            None,
            &mut || false,
            Duration::from_secs(2),
            RunOpts {
                stdout: StdoutMode::Stream {
                    max_line: 1024,
                    max_stream: 16 * 1024,
                },
                capture_stderr: false,
                ..RunOpts::default()
            },
        );
        assert_eq!(out.end, End::StreamTooLarge);
        assert!(out.stream.as_ref().is_some_and(|s| s.stream_overflow));
        assert!(t0.elapsed() < Duration::from_secs(4), "{:?}", t0.elapsed());
    }

    #[test]
    fn stderr_is_captured_up_to_4kib_only_when_enabled() {
        let t = Tmp::new("stderr-cap");
        let bin = t.script(
            "err.sh",
            "i=0\nwhile [ $i -lt 100 ]; do printf '0123456789012345678901234567890123456789012345678901234567890123' >&2; i=$((i+1)); done\necho ok",
        );
        // オフ（既定）では stderr を読まない
        let off = run(
            &bin,
            &[],
            &t.0,
            Duration::from_secs(5),
            Duration::from_secs(1),
            None,
        );
        assert_eq!(off.end, End::Ok);
        assert!(off.stderr.is_empty());

        // オンでは先頭 MAX_STDERR（4 KiB）だけ持つ
        let on = run_with_opts(
            &bin,
            &[],
            &t.0,
            Duration::from_secs(5),
            Duration::from_secs(1),
            None,
            &mut || false,
            Duration::from_secs(2),
            RunOpts {
                stdout: StdoutMode::Text,
                capture_stderr: true,
                ..RunOpts::default()
            },
        );
        assert_eq!(on.end, End::Ok);
        assert_eq!(on.stderr.len(), MAX_STDERR);
    }
}
