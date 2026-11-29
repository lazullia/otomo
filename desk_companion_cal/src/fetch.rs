//! r41: 予定の取得。ファイルはそのまま読む。URL は `curl` を子プロセスで呼ぶ（この crate は TLS を持たない）。
//! URL は引数に載せない（ほかの処理から見えないよう、curl の設定を標準入力で渡す `-K -`）。
//! エラー・記録に URL・curl の標準エラー（ホスト名が入りうる）を出さない。終了コードだけ。
use crate::config::Source;
use std::io::Write;
use std::process::{Command, Stdio};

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
    let mut ch = Command::new(curl)
        .args([
            "-fsS",
            "--max-time",
            "20",
            "--max-filesize",
            "5000000",
            "--proto",
            "=https,http",
            "-K",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("curl を起動できない（{}）", e.kind()))?;
    let cfg = format!("url = \"{url}\"\n");
    ch.stdin
        .take()
        .ok_or("curl に渡せない")?
        .write_all(cfg.as_bytes())
        .map_err(|_| "curl に渡せない".to_string())?;
    let out = ch
        .wait_with_output()
        .map_err(|e| format!("curl を待てない（{}）", e.kind()))?;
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
}
