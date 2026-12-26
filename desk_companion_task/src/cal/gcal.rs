//! Google カレンダーへの書き込み。この crate は TLS も暗号も持たないので、署名は `openssl`、通信は `curl` を子プロセスで呼ぶ。
//!
//! - 認証はサービスアカウント（JWT を RS256 で署名 → アクセストークン。1 時間ごとに取り直す）。オーナーの Google アカウントの
//!   パスワードやリフレッシュトークンは持たない。書けるのは、オーナーがそのサービスアカウントに共有したカレンダーだけ
//! - 秘密（鍵・JWT・トークン）は引数に載せない（ほかの処理から見える）。鍵は openssl の標準入力、ほかは curl の設定（`-K -`）で渡す
//! - エラーと記録には HTTP の番号だけを出す（応答の本文・トークンは出さない）
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const API_BASE: &str = "https://www.googleapis.com/calendar/v3";
/// 予定だけを読み書きできる範囲（カレンダーそのものの設定や共有は変えられない）
pub const SCOPE: &str = "https://www.googleapis.com/auth/calendar.events";
/// `openssl` 署名の待ち時間の上限（`curl` の `--max-time 20` に合わせる）
pub const OPENSSL_TIMEOUT_S: u64 = 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub client_email: String,
    pub private_key: String,
}

pub fn read_key(path: &Path) -> Result<Key, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(m) = std::fs::metadata(path) {
            if m.permissions().mode() & 0o077 != 0 {
                eprintln!("[task-cal] 注意: 鍵のファイルがほかの人にも読める（0600 をすすめる）");
            }
        }
    }
    let s = std::fs::read_to_string(path).map_err(|e| format!("鍵が読めない（{}）", e.kind()))?;
    let v: serde_json::Value =
        serde_json::from_str(&s).map_err(|_| "鍵の JSON を読めない".to_string())?;
    let f = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let (client_email, private_key) = (f("client_email"), f("private_key"));
    if f("type") != "service_account" || client_email.is_empty() || !private_key.contains("PRIVATE KEY") {
        return Err("サービスアカウントの鍵（type: service_account）ではない".into());
    }
    Ok(Key {
        client_email,
        private_key,
    })
}

pub fn b64url(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    s
}

/// URL の 1 区切りに入れる形（英数字と `-._~` 以外を %XX）
pub fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// curl の設定ファイルの "…" の中に入れる形（`\` と `"` を逃がす。改行は入れない）
fn quote(s: &str) -> Result<String, String> {
    if s.contains(['\n', '\r']) {
        return Err("改行を含む値は渡せない".into());
    }
    Ok(s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// 外とのやりとり（試験では差し替える）
pub trait Http {
    /// `form` は application/x-www-form-urlencoded、それ以外は JSON。返すのは (HTTP の番号, 本文)
    fn call(
        &mut self,
        method: &str,
        url: &str,
        bearer: Option<&str>,
        body: Option<&str>,
        form: bool,
    ) -> Result<(u16, String), String>;
    /// `input` に RS256 の署名をする
    fn sign(&mut self, key_pem: &str, input: &[u8]) -> Result<Vec<u8>, String>;
}

pub struct Curl {
    pub curl: PathBuf,
    pub openssl: PathBuf,
    /// 署名する文を一時に置く場所（0700。秘密ではない）
    pub tmp_dir: PathBuf,
}

impl Curl {
    fn sign_with_timeout(&self, key_pem: &str, input: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
        crate::make_private_dir(&self.tmp_dir).map_err(|e| format!("一時の場所を作れない（{}）", e.kind()))?;
        let f = crate::write_private_atomic(&self.tmp_dir, "jwt-input", input)
            .map_err(|e| format!("署名の下書きを置けない（{}）", e.kind()))?;
        let r = (|| {
            let mut cmd = Command::new(&self.openssl);
            cmd.args(["dgst", "-sha256", "-sign", "/dev/stdin"]).arg(&f);
            let out = crate::run_with_stdin(cmd, key_pem.as_bytes(), "openssl", Some(timeout))?;
            if !out.status.success() || out.stdout.is_empty() {
                return Err("署名できない（鍵の形を確かめる）".to_string());
            }
            Ok(out.stdout)
        })();
        let _ = std::fs::remove_file(&f);
        r
    }
}

impl Http for Curl {
    fn call(
        &mut self,
        method: &str,
        url: &str,
        bearer: Option<&str>,
        body: Option<&str>,
        form: bool,
    ) -> Result<(u16, String), String> {
        let mut cfg = format!(
            "url = \"{}\"\nrequest = \"{}\"\nwrite-out = \"\\n%{{http_code}}\"\n",
            quote(url)?,
            quote(method)?
        );
        if let Some(t) = bearer {
            cfg.push_str(&format!("header = \"Authorization: Bearer {}\"\n", quote(t)?));
        }
        if let Some(b) = body {
            let ct = if form {
                "application/x-www-form-urlencoded"
            } else {
                "application/json; charset=utf-8"
            };
            cfg.push_str(&format!("header = \"Content-Type: {ct}\"\n"));
            cfg.push_str(&format!("data-binary = \"{}\"\n", quote(b)?));
        }
        let mut cmd = Command::new(&self.curl);
        cmd.args(["-sS", "--max-time", "20", "--proto", "=https", "-K", "-"]);
        let out = crate::run_with_stdin(cmd, cfg.as_bytes(), "curl", None)?;
        if !out.status.success() {
            return Err(format!(
                "つながらない（curl の終了 {}）",
                out.status.code().map(|c| c.to_string()).unwrap_or_else(|| "?".into())
            ));
        }
        let s = String::from_utf8_lossy(&out.stdout).to_string();
        let (b, code) = s.rsplit_once('\n').ok_or("応答の形が違う")?;
        let code = code.trim().parse::<u16>().map_err(|_| "応答の番号が読めない".to_string())?;
        Ok((code, b.to_string()))
    }

    fn sign(&mut self, key_pem: &str, input: &[u8]) -> Result<Vec<u8>, String> {
        self.sign_with_timeout(key_pem, input, Duration::from_secs(OPENSSL_TIMEOUT_S))
    }
}

/// サービスアカウントの JWT（署名する前の `header.claims`）
pub fn jwt_input(email: &str, now: i64) -> String {
    let h = b64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let c = serde_json::json!({
        "iss": email,
        "scope": SCOPE,
        "aud": TOKEN_URL,
        "iat": now,
        "exp": now + 3600,
    });
    format!("{h}.{}", b64url(c.to_string().as_bytes()))
}

pub struct Client<H: Http> {
    pub http: H,
    pub key: Key,
    pub calendar_id: String,
    token: Option<(String, i64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Put {
    Updated,
    Inserted,
}

impl<H: Http> Client<H> {
    pub fn new(http: H, key: Key, calendar_id: String) -> Self {
        Self {
            http,
            key,
            calendar_id,
            token: None,
        }
    }

    fn token(&mut self, now: i64) -> Result<String, String> {
        if let Some((t, exp)) = &self.token {
            if now < exp - 60 {
                return Ok(t.clone());
            }
        }
        let input = jwt_input(&self.key.client_email, now);
        let sig = self.http.sign(&self.key.private_key, input.as_bytes())?;
        let form = format!(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion={input}.{}",
            b64url(&sig)
        );
        let (code, body) = self.http.call("POST", TOKEN_URL, None, Some(&form), true)?;
        if code != 200 {
            return Err(format!("トークンを取れない（HTTP {code}。鍵が消されていないか確かめる）"));
        }
        let v: serde_json::Value = serde_json::from_str(&body).map_err(|_| "トークンの応答が読めない".to_string())?;
        let t = v
            .get("access_token")
            .and_then(|x| x.as_str())
            .ok_or("トークンの応答に access_token が無い")?
            .to_string();
        let exp = now + v.get("expires_in").and_then(|x| x.as_i64()).unwrap_or(3600);
        self.token = Some((t.clone(), exp));
        Ok(t)
    }

    /// 予定を置く（あれば書き直し、無ければ作る）。`body` には `id` を入れておく
    pub fn put_event(&mut self, event_id: &str, body: &serde_json::Value, now: i64) -> Result<Put, String> {
        let base = format!("{API_BASE}/calendars/{}/events", pct(&self.calendar_id));
        let text = body.to_string();
        for attempt in 0..2 {
            let tok = self.token(now)?;
            let (code, _) = self.http.call(
                "PUT",
                &format!("{base}/{}", pct(event_id)),
                Some(&tok),
                Some(&text),
                false,
            )?;
            let code = if code == 404 {
                let (c, _) = self.http.call("POST", &base, Some(&tok), Some(&text), false)?;
                if (200..300).contains(&c) {
                    return Ok(Put::Inserted);
                }
                c
            } else {
                code
            };
            match code {
                200..=299 => return Ok(Put::Updated),
                // トークンが早く切れた。取り直して 1 回だけやり直す
                401 if attempt == 0 => self.token = None,
                403 | 404 => {
                    return Err(format!(
                        "書けない（HTTP {code}。カレンダーをサービスアカウントに「予定の変更」で共有したか、calendar_id を確かめる）"
                    ))
                }
                c => return Err(format!("書けない（HTTP {c}）")),
            }
        }
        Err("書けない（HTTP 401）".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::process::Stdio;

    #[derive(Default)]
    struct Fake {
        replies: VecDeque<(u16, String)>,
        calls: Vec<(String, String, Option<String>, Option<String>)>,
        signs: usize,
    }

    impl Http for Fake {
        fn call(&mut self, m: &str, u: &str, b: Option<&str>, body: Option<&str>, _f: bool) -> Result<(u16, String), String> {
            self.calls.push((m.into(), u.into(), b.map(Into::into), body.map(Into::into)));
            self.replies.pop_front().ok_or_else(|| "no reply".to_string())
        }
        fn sign(&mut self, _k: &str, _i: &[u8]) -> Result<Vec<u8>, String> {
            self.signs += 1;
            Ok(vec![1, 2, 3])
        }
    }

    fn client(replies: &[(u16, &str)]) -> Client<Fake> {
        let f = Fake {
            replies: replies.iter().map(|(c, b)| (*c, b.to_string())).collect(),
            ..Default::default()
        };
        Client::new(
            f,
            Key {
                client_email: "bot@p.iam.gserviceaccount.com".into(),
                private_key: "-----BEGIN PRIVATE KEY-----".into(),
            },
            "abc@group.calendar.google.com".into(),
        )
    }

    const TOK: &str = r#"{"access_token":"ya29.t","expires_in":3599}"#;

    #[test]
    fn b64url_known_values() {
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn update_then_insert_and_token_reuse() {
        let mut c = client(&[(200, TOK), (200, "{}"), (404, "{}"), (200, "{}")]);
        let body = serde_json::json!({"id": "dc61"});
        assert_eq!(c.put_event("dc61", &body, 1000), Ok(Put::Updated));
        assert_eq!(c.put_event("dc61", &body, 1100), Ok(Put::Inserted));
        let calls = &c.http.calls;
        assert_eq!(c.http.signs, 1, "トークンは使い回す");
        assert_eq!(calls[0].1, TOKEN_URL);
        assert!(calls[0].3.as_deref().unwrap().contains("assertion="));
        assert_eq!(calls[1].0, "PUT");
        assert_eq!(
            calls[1].1,
            "https://www.googleapis.com/calendar/v3/calendars/abc%40group.calendar.google.com/events/dc61"
        );
        assert_eq!(calls[1].2.as_deref(), Some("ya29.t"));
        assert_eq!((calls[3].0.as_str(), calls[3].1.ends_with("/events")), ("POST", true));
    }

    #[test]
    fn retries_once_on_401_and_explains_403() {
        let mut c = client(&[(200, TOK), (401, ""), (200, TOK), (200, "{}")]);
        assert_eq!(c.put_event("dc61", &serde_json::json!({}), 0), Ok(Put::Updated));
        assert_eq!(c.http.signs, 2);
        let mut c = client(&[(200, TOK), (403, "secret body")]);
        let e = c.put_event("dc61", &serde_json::json!({}), 0).unwrap_err();
        assert!(e.contains("403") && e.contains("共有") && !e.contains("secret"), "{e}");
        let mut c = client(&[(400, "nope")]);
        assert!(c.put_event("dc61", &serde_json::json!({}), 0).unwrap_err().contains("トークン"));
    }

    #[test]
    fn jwt_claims() {
        let s = jwt_input("bot@x", 100);
        let (_, c) = s.split_once('.').unwrap();
        assert!(!s.contains('='));
        assert_eq!(c, b64url(br#"{"aud":"https://oauth2.googleapis.com/token","exp":3700,"iat":100,"iss":"bot@x","scope":"https://www.googleapis.com/auth/calendar.events"}"#));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("task-cal-gcal-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 本物の openssl で署名し、公開鍵で確かめる（鍵は試験のたびに作る）
    #[test]
    fn openssl_signature_verifies() {
        let d = tmp("sig");
        let pem = d.join("k.pem");
        let ok = Command::new("/usr/bin/openssl")
            .args(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out"])
            .arg(&pem)
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("openssl が無いので飛ばす");
            return;
        }
        let mut h = Curl {
            curl: "/usr/bin/curl".into(),
            openssl: "/usr/bin/openssl".into(),
            tmp_dir: d.join("tmp"),
        };
        let input = jwt_input("bot@x", 100);
        let sig = h.sign(&std::fs::read_to_string(&pem).unwrap(), input.as_bytes()).unwrap();
        assert_eq!(sig.len(), 256);
        assert!(!d.join("tmp/jwt-input").exists(), "下書きは消す");
        std::fs::write(d.join("in"), &input).unwrap();
        std::fs::write(d.join("sig"), &sig).unwrap();
        Command::new("/usr/bin/openssl")
            .args(["pkey", "-pubout", "-in"])
            .arg(&pem)
            .arg("-out")
            .arg(d.join("pub"))
            .status()
            .unwrap();
        let v = Command::new("/usr/bin/openssl")
            .args(["dgst", "-sha256", "-verify"])
            .arg(d.join("pub"))
            .arg("-signature")
            .arg(d.join("sig"))
            .arg(d.join("in"))
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&v.stdout).contains("Verified OK"));
        assert!(h.sign("not a key", b"x").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 偽の curl: 引数と標準入力を書き出し、本文と番号を返す
    #[test]
    fn curl_secrets_go_by_stdin() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("curl");
        let p = d.join("curl");
        std::fs::write(
            &p,
            format!("#!/bin/sh\necho \"$@\" > {0}/args\ncat > {0}/stdin\nprintf '{{\"ok\":1}}\\n204'\n", d.display()),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut h = Curl {
            curl: p,
            openssl: "/usr/bin/openssl".into(),
            tmp_dir: d.join("tmp"),
        };
        let r = h
            .call("PUT", "https://x.invalid/e", Some("ya29.SECRET"), Some(r#"{"summary":"「a\"b\\c」"}"#), false)
            .unwrap();
        assert_eq!(r, (204, "{\"ok\":1}".to_string()));
        let args = std::fs::read_to_string(d.join("args")).unwrap();
        assert!(!args.contains("SECRET") && !args.contains("summary"), "{args}");
        let stdin = std::fs::read_to_string(d.join("stdin")).unwrap();
        assert!(stdin.contains("header = \"Authorization: Bearer ya29.SECRET\""));
        assert!(stdin.contains(r#"data-binary = "{\"summary\":\"「a\\\"b\\\\c」\"}""#), "{stdin}");
        assert!(h.call("GET", "https://x.invalid/\n", None, None, false).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reads_only_service_account_keys() {
        let d = tmp("key");
        let f = d.join("k.json");
        std::fs::write(&f, r#"{"type":"service_account","client_email":"bot@x","private_key":"-----BEGIN PRIVATE KEY-----\nAA\n-----END PRIVATE KEY-----\n"}"#).unwrap();
        assert_eq!(read_key(&f).unwrap().client_email, "bot@x");
        std::fs::write(&f, r#"{"type":"authorized_user","client_email":"a","private_key":"PRIVATE KEY"}"#).unwrap();
        assert!(read_key(&f).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn write_script(p: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_path_buf()
    }

    #[test]
    fn curl_and_openssl_reap_child_on_stdin_write_failure_and_missing_cmd() {
        let d = tmp("reap");
        let big = "a".repeat(262_144);

        // 存在しないコマンド（curl / openssl）
        let mut h_missing = Curl {
            curl: d.join("no-such-curl"),
            openssl: d.join("no-such-openssl"),
            tmp_dir: d.join("tmp"),
        };
        let e = h_missing.call("GET", "https://x.invalid/e", None, None, false).unwrap_err();
        assert!(e.contains("curl を起動できない"), "{e}");
        let e = h_missing.sign("key", b"in").unwrap_err();
        assert!(e.contains("openssl を起動できない"), "{e}");
        assert!(!d.join("tmp/jwt-input").exists(), "失敗しても下書きは消す");

        // curl: 標準入力を閉じて生き残る子 / すぐ終わる子
        let pid_curl_sleep = d.join("pid-curl-sleep");
        let curl_sleep = write_script(
            &d.join("curl-sleep"),
            &format!("echo $$ > {}\nexec <&-\nexec sleep 30", pid_curl_sleep.display()),
        );
        let mut h = Curl {
            curl: curl_sleep,
            openssl: d.join("no-such-openssl"),
            tmp_dir: d.join("tmp"),
        };
        let t0 = std::time::Instant::now();
        let e = h.call("POST", "https://x.invalid/e", None, Some(&big), false).unwrap_err();
        assert!(e.contains("curl に渡せない"), "{e}");
        assert!(t0.elapsed() < Duration::from_secs(5));
        let pid: i32 = std::fs::read_to_string(&pid_curl_sleep).unwrap().trim().parse().unwrap();
        assert!(!crate::alive(pid), "curl の子 {pid} が残っている");

        let pid_curl_exit = d.join("pid-curl-exit");
        h.curl = write_script(
            &d.join("curl-exit"),
            &format!("echo $$ > {}\nexit 1", pid_curl_exit.display()),
        );
        let e = h.call("POST", "https://x.invalid/e", None, Some(&big), false).unwrap_err();
        assert!(e.contains("curl に渡せない"), "{e}");
        let pid: i32 = std::fs::read_to_string(&pid_curl_exit).unwrap().trim().parse().unwrap();
        assert!(!crate::alive(pid), "curl のゾンビ {pid} が残っている");

        // openssl: 標準入力を閉じて生き残る子 / すぐ終わる子
        let pid_ssl_sleep = d.join("pid-ssl-sleep");
        h.openssl = write_script(
            &d.join("ssl-sleep"),
            &format!("echo $$ > {}\nexec <&-\nexec sleep 30", pid_ssl_sleep.display()),
        );
        let t0 = std::time::Instant::now();
        let e = h.sign(&big, b"payload").unwrap_err();
        assert!(e.contains("openssl に渡せない"), "{e}");
        assert!(t0.elapsed() < Duration::from_secs(5));
        let pid: i32 = std::fs::read_to_string(&pid_ssl_sleep).unwrap().trim().parse().unwrap();
        assert!(!crate::alive(pid), "openssl の子 {pid} が残っている");
        assert!(!d.join("tmp/jwt-input").exists(), "失敗しても下書きは消す");

        let pid_ssl_exit = d.join("pid-ssl-exit");
        h.openssl = write_script(
            &d.join("ssl-exit"),
            &format!("echo $$ > {}\nexit 1", pid_ssl_exit.display()),
        );
        let e = h.sign(&big, b"payload").unwrap_err();
        assert!(e.contains("openssl に渡せない"), "{e}");
        let pid: i32 = std::fs::read_to_string(&pid_ssl_exit).unwrap().trim().parse().unwrap();
        assert!(!crate::alive(pid), "openssl のゾンビ {pid} が残っている");

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn openssl_timeout_kills_and_reaps_child() {
        let d = tmp("timeout");
        let pid_file = d.join("pid");
        let slow_ssl = write_script(
            &d.join("slow-openssl"),
            &format!("echo $$ > {}\nexec sleep 30", pid_file.display()),
        );
        let h = Curl {
            curl: "/usr/bin/curl".into(),
            openssl: slow_ssl,
            tmp_dir: d.join("tmp"),
        };
        let t0 = std::time::Instant::now();
        let e = h
            .sign_with_timeout("dummy-key", b"payload", Duration::from_millis(250))
            .unwrap_err();
        assert!(e.contains("時間内"), "{e}");
        assert!(t0.elapsed() < Duration::from_secs(5), "時間切れで打ち切られていない");
        let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        assert!(!crate::alive(pid), "時間切れの openssl（{pid}）が残っている");
        assert!(!d.join("tmp/jwt-input").exists(), "時間切れでも下書きは消す");
        let _ = std::fs::remove_dir_all(&d);
    }
}
