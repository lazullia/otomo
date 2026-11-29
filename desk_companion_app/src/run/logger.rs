//! 記録（`Logger`）と、0600 で開く・メモリの量を読む小物

use super::*;

pub struct Logger {
    pub(super) f: Option<std::fs::File>,
    pub(super) t0: Instant,
    /// r25: 会話文（聞き取った文・返事の文など）を書くか。既定 false（字数だけ）。`--log-text` で true
    pub text: bool,
}

/// r25: 会話文を記録に出す形。`on` なら「文」、そうでなければ字数だけ（`docs/records/design-log-r24.md` 案 D）
pub fn said(t: &str, on: bool) -> String {
    if on {
        format!("「{t}」")
    } else {
        format!("（{} 字）", t.chars().count())
    }
}

/// r106: 会話文・個人の情報が入りうるファイルを 0600 で開く（無ければ作る。umask に任せない）。
/// `append` でなければ中を空にする。前からあって権限が緩いファイルも 0600 に締める（ext-log と同じ）
pub fn open_private(path: &std::path::Path, append: bool) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(f)
}

impl Logger {
    /// live の記録（`--log`）。r106: 0600 で作る（r105 までは File::create で umask 任せ＝ふつう 0644）
    pub fn new(path: Option<&PathBuf>, t0: Instant) -> Self {
        Self {
            f: path.map(|p| open_private(p, false).expect("記録の置き場")),
            t0,
            text: false,
        }
    }
    /// r25: 会話文を `self.text` に従って出す
    pub fn said(&self, t: &str) -> String {
        said(t, self.text)
    }
    pub fn line(&mut self, s: String) {
        let l = format!("{:>7}ms {s}", self.t0.elapsed().as_millis());
        println!("{l}");
        if let Some(f) = self.f.as_mut() {
            let _ = writeln!(f, "{l}");
        }
    }
}

pub fn rss_kb(pid: u32) -> Option<u64> {
    let o = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&o.stdout).trim().parse().ok()
}

pub fn rss_text(pid: u32) -> String {
    rss_kb(pid)
        .map(|k| format!("{:.1} MB", k as f64 / 1024.0))
        .unwrap_or_else(|| "-".into())
}

/// 終わりのまとめ（応答の時間、LLM の返事の回数と時間、まざり）を記録に書く
/// r133: 区間ごとの遅れ（件数・p50・p95）を 1 行足す
pub(super) fn log_summary(
    results: &[RunResult],
    latency: &crate::timing::Latency,
    has_llm: bool,
    log: &mut Logger,
) {
    let totals: Vec<u64> = results
        .iter()
        .filter_map(|r| r.breakdown.map(|b| b.total_ms))
        .collect();
    let t2s: Vec<u64> = results
        .iter()
        .filter_map(|r| r.breakdown.map(|b| b.text_to_sound_ms))
        .collect();
    log.line(format!(
        "まとめ: 応答の時間 最小・中央・最大 {:?} ms、文を渡してから声の出始め {:?} ms",
        summarize(&totals),
        summarize(&t2s)
    ));
    log.line(latency.line("まとめ（区間の遅れ）"));
    if has_llm {
        let th: Vec<u64> = results
            .iter()
            .filter(|r| r.from_llm)
            .filter_map(|r| r.think_ms.map(|x| x as u64))
            .collect();
        let fb = results.iter().filter(|r| !r.from_llm).count();
        log.line(format!("まとめ（返事を考える）: LLM の返事 {} 回・固定の返事に戻した {fb} 回、LLM の時間 最小・中央・最大 {:?} ms", th.len(), summarize(&th)));
        let mx = results.iter().filter(|r| r.mix.is_some()).count();
        let smx = results.iter().filter(|r| r.spoken_mix.is_some()).count();
        log.line(format!(
            "まとめ（まざり）: 生の返事にまざり {mx}/{} 回、話した文に残ったまざり {smx}/{} 回",
            results.len(),
            results.len()
        ));
    }
}
