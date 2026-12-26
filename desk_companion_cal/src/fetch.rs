//! r41: 予定の取得。ファイルはそのまま読む。URL は `curl` を子プロセスで呼ぶ（この crate は TLS を持たない）。
//! URL は引数に載せない（ほかの処理から見えないよう、curl の設定を標準入力で渡す `-K -`）。
//! エラー・記録に URL・curl の標準エラー（ホスト名が入りうる）を出さない。終了コードだけ。
use crate::config::Source;
use std::io::{Read, Write};
use std::process::{Child, Command, Output, Stdio};

pub const MAX_BYTES: u64 = 5_000_000;

fn read_url(src: &Source) -> Result<String, String> {
    let raw = match src {
        Source::UrlEnv(k) => std::env::var(k).map_err(|_| format!("環境変数 {k} が無い"))?,
        Source::UrlFile(p) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(m) = std::fs::metadata(p) {
                    if m.permissions().mode() & 0o077 != 0 {
                        eprintln!("[cal-bridge] 注意: URL のファイルがほかの人にも読める（0600 をすすめる）");
                    }
                }
            }
            std::fs::read_to_string(p)
                .map_err(|e| format!("URL のファイルが読めない（{}）", e.kind()))?
        }
        Source::File(_) => unreachable!(),
    };
    let u = raw.trim().to_string();
    let u = match u.strip_prefix("webcal://") {
        Some(rest) => format!("https://{rest}"),
        None => u,
    };
    if !(u.starts_with("https://") || u.starts_with("http://"))
        || u.contains(['\n', '\r', '"', '\\'])
    {
        return Err("URL の形が違う（https:// で始まる 1 行。中身は出さない）".into());
    }
    Ok(u)
}

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn as_mut(&mut self) -> &mut Child {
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
/// 途中のどの失敗でも子を kill してから wait し、ゾンビや取り残しを残さない。
fn run_with_stdin(mut cmd: Command, input: &[u8], label: &str) -> Result<Output, String> {
    let child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{label} を起動できない（{}）", e.kind()))?;
    let mut ch = ChildGuard(Some(child));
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
    Ok(Output {
        status,
        stdout,
        stderr: Vec::new(),
    })
}

/// 予定の文（ICS）を取る。
pub fn fetch(src: &Source, curl: &str) -> Result<String, String> {
    if let Source::File(p) = src {
        let m =
            std::fs::metadata(p).map_err(|e| format!("ICS ファイルが読めない（{}）", e.kind()))?;
        if m.len() > MAX_BYTES {
            return Err("ICS ファイルが大きすぎる（5 MB まで）".into());
        }
        return std::fs::read_to_string(p)
            .map_err(|e| format!("ICS ファイルが読めない（{}）", e.kind()));
    }
    let url = read_url(src)?;
    let mut cmd = Command::new(curl);
    cmd.args([
        "-fsS",
        "--max-time",
        "20",
        "--max-filesize",
        "5000000",
        "--proto",
        "=https,http",
        "-K",
        "-",
    ]);
    let cfg = format!("url = \"{url}\"\n");
    let out = run_with_stdin(cmd, cfg.as_bytes(), "curl")?;
    if !out.status.success() {
        return Err(format!(
            "取得に失敗（curl の終了 {}。URL は出さない）",
            out.status
                .code()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".into())
        ));
    }
    String::from_utf8(out.stdout).map_err(|_| "取得した文が UTF-8 でない".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("cal-fetch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 偽の curl: 引数と標準入力を書き出し、ICS を返す（または失敗して URL を標準エラーに出す）
    fn fake_curl(d: &std::path::Path, fail: bool) -> String {
        let p = d.join("curl");
        let body = if fail {
            "cat > \"$D/stdin\"; echo \"curl: (22) https://example.invalid/secret-abc\" >&2; exit 22".to_string()
        } else {
            "echo \"$@\" > \"$D/args\"; cat > \"$D/stdin\"; printf 'BEGIN:VCALENDAR\\r\\nEND:VCALENDAR\\r\\n'".to_string()
        };
        std::fs::write(&p, format!("#!/bin/sh\nD={}\n{body}\n", d.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    #[test]
    fn url_goes_by_stdin_not_args() {
        let d = tmp("ok");
        let f = d.join("url");
        std::fs::write(&f, "webcal://example.invalid/secret-abc.ics\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let s = fetch(
            &Source::UrlFile(f.display().to_string()),
            &fake_curl(&d, false),
        )
        .unwrap();
        assert!(s.contains("BEGIN:VCALENDAR"));
        let args = std::fs::read_to_string(d.join("args")).unwrap();
        assert!(!args.contains("secret"), "URL を引数に載せない");
        let stdin = std::fs::read_to_string(d.join("stdin")).unwrap();
        assert_eq!(
            stdin, "url = \"https://example.invalid/secret-abc.ics\"\n",
            "webcal は https に"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn errors_do_not_show_url() {
        let d = tmp("ng");
        let f = d.join("url");
        std::fs::write(&f, "https://example.invalid/secret-abc.ics").unwrap();
        let e = fetch(
            &Source::UrlFile(f.display().to_string()),
            &fake_curl(&d, true),
        )
        .unwrap_err();
        assert!(
            e.contains("22") && !e.contains("secret") && !e.contains("example"),
            "{e}"
        );
        std::fs::write(&f, "ftp://example.invalid/secret").unwrap();
        let e = fetch(&Source::UrlFile(f.display().to_string()), "curl").unwrap_err();
        assert!(!e.contains("secret"), "{e}");
        let e = fetch(
            &Source::UrlEnv("CAL_ICS_URL_SURELY_UNSET_R41".into()),
            "curl",
        )
        .unwrap_err();
        assert!(e.contains("環境変数"));
        let _ = std::fs::remove_dir_all(&d);
    }

    fn write_script(p: &std::path::Path, body: &str) -> String {
        std::fs::write(p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    fn pid_exists(pid: &str) -> bool {
        Command::new("/bin/kill")
            .args(["-0", pid])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    #[test]
    fn reaps_child_on_stdin_write_failure_and_missing_cmd() {
        let d = tmp("reap");
        let f = d.join("url");
        let big_url = format!("https://example.invalid/secret-{}", "a".repeat(262_144));
        std::fs::write(&f, &big_url).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let src = Source::UrlFile(f.display().to_string());

        // 存在しないコマンドは起動失敗で戻る（URL は出さない）
        let missing = d.join("no-such-curl").display().to_string();
        let e = fetch(&src, &missing).unwrap_err();
        assert!(e.contains("curl を起動できない") && !e.contains("secret"), "{e}");

        // 標準入力を閉じて生き残る子: 書き込み失敗時に kill + wait されて残らない
        let pid_sleep = d.join("pid-sleep");
        let close_and_sleep = write_script(
            &d.join("close-sleep"),
            &format!("echo $$ > {}\nexec <&-\nexec sleep 30", pid_sleep.display()),
        );
        let t0 = std::time::Instant::now();
        let e = fetch(&src, &close_and_sleep).unwrap_err();
        assert!(e.contains("curl に渡せない") && !e.contains("secret"), "{e}");
        assert!(t0.elapsed() < std::time::Duration::from_secs(5), "子を殺さず待っていない");
        let pid = std::fs::read_to_string(&pid_sleep).unwrap();
        let pid = pid.trim();
        assert!(!pid.is_empty() && !pid_exists(pid), "子プロセス {pid} が残っている");

        // すぐ終わる子への書き込み失敗でも wait 済みでゾンビを残さない
        let pid_exit = d.join("pid-exit");
        let immediate_exit = write_script(
            &d.join("exit-now"),
            &format!("echo $$ > {}\nexit 0", pid_exit.display()),
        );
        let e = fetch(&src, &immediate_exit).unwrap_err();
        assert!(e.contains("curl に渡せない"), "{e}");
        let pid = std::fs::read_to_string(&pid_exit).unwrap();
        let pid = pid.trim();
        assert!(!pid.is_empty() && !pid_exists(pid), "ゾンビ {pid} が残っている");

        let _ = std::fs::remove_dir_all(&d);
    }
}
