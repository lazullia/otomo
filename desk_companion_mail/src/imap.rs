//! r43: IMAP の取り口（既定オフ）。`curl` を子プロセスで呼び、読み取りだけで新着を取る。
//! - 送る IMAP のコマンドは許可したものだけ（`EXAMINE`・`UID SEARCH UID n:*`・`UID SEARCH UID a:b`・`UID FETCH n (UID BODY.PEEK[]<0.N>)`）。
//!   SELECT・STORE・EXPUNGE・COPY・DELETE などの書き込みや既読になるものは作れない（`Cmd::render` が `allowed` を通す）
//! - ホスト名・ユーザー名・パスワード・コマンドは curl の引数に出さず、標準入力の設定（`-K -`）で渡す。argv は `-q -K -` だけ
//! - curl の標準エラーは捨てる（ホスト名が入りうる）。記録は理由コードと終了コードの数だけ
//! - 取ったメールは curl の標準出力からメモリへ（一時ファイルに書かない）
//! - r106: 起動時・`--dry-run` で `UID SEARCH UID 1:*`（全件）を送らない。基準は EXAMINE の `UIDNEXT`。
//!   状態（UIDVALIDITY・最後の UID）は `state_file`（または `--state-file`）があれば 0600 で書き、起動し直しても引き継ぐ。
//!   無い・壊れている・読めない・別の口座のものなら `UIDNEXT` から始める（過去のメールは流さない）
//!
//! - 2026-11-11: 実際の Gmail で、curl の自前の命令では FETCH の中身（literal）が捨てられ、見出しの行しか出ないと分かった。
//!   既定の取り口を python の imaplib（`imap_helper.py`、`python3 -I -c` で呼ぶ。接続先・パスワード・コマンドは標準入力の JSON）
//!   にした。curl（`"transport": "curl"`）は偽の curl での確かめ用に残す。くわしくは `docs/mail-imap-r43.md`。
use crate::config::{boolean, int, only};
use crate::scan::{Counts, Found};
use serde_json::Value;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Python,
    Curl,
}

/// python の取り口の本体（`python3 -I -c` に渡す）
pub const HELPER_PY: &str = include_str!("imap_helper.py");

#[derive(Debug, Clone, PartialEq)]
pub struct ImapCfg {
    pub host: String,
    pub port: u32,
    pub mailbox: String,
    pub username: String,
    pub password_file: String,
    pub poll_interval_secs: u32,
    pub fetch_max_bytes: u32,
    pub max_per_poll: u32,
    pub curl_path: String,
    /// 2026-11-11: 取り口（`Python` が既定。`Curl` は FETCH の中身が取れないので、偽の curl での確かめ用）
    pub transport: Transport,
    pub python_path: String,
    pub connect_timeout: u32,
    pub max_time: u32,
    pub auth_fail_limit: u32,
    /// r106: 最後に見た UID を書く状態ファイル（無ければメモリだけ）
    pub state_file: Option<String>,
}

fn s_field(v: &Value, k: &str) -> Result<Option<String>, String> {
    match v.get(k) {
        None => Ok(None),
        Some(x) => x
            .as_str()
            .map(|s| Some(s.to_string()))
            .ok_or_else(|| format!("source.{k} は文字列で書いてください")),
    }
}
fn ranged(v: &Value, k: &str, d: u32, lo: u32, hi: u32) -> Result<u32, String> {
    let x = int(v, k, d)?;
    if x < lo || x > hi {
        return Err(format!("source.{k} は {lo}〜{hi}"));
    }
    Ok(x)
}

/// `source: {"type":"imap", …}` を読む（値そのものはエラーに出さない）
pub fn parse_cfg(v: &Value) -> Result<ImapCfg, String> {
    only(
        v,
        &[
            "type",
            "url_host",
            "port",
            "mailbox",
            "username",
            "password_file",
            "poll_interval_secs",
            "fetch_max_bytes",
            "max_per_poll",
            "curl_path",
            "transport",
            "python_path",
            "connect_timeout",
            "max_time",
            "tls_verify",
            "auth_fail_limit",
            "state_file",
            "_comment",
        ],
        "source",
    )?;
    let host = s_field(v, "url_host")?
        .unwrap_or_default()
        .to_ascii_lowercase();
    if host.contains("://") {
        return Err(
            "source.url_host にスキームは書かない（imaps に固定。平文の imap は使えない）".into(),
        );
    }
    if host.is_empty()
        || host.len() > 253
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        || host.starts_with(['.', '-'])
    {
        return Err("source.url_host はホスト名（英数字・.・-）".into());
    }
    let mailbox = s_field(v, "mailbox")?.unwrap_or_else(|| "INBOX".into());
    if mailbox.is_empty()
        || mailbox.len() > 100
        || !mailbox
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
    {
        return Err("source.mailbox は英数字と ._-/ だけ（日本語のフォルダ名は未対応）".into());
    }
    let username = s_field(v, "username")?.unwrap_or_default();
    if username.is_empty()
        || username.len() > 256
        || username.contains(':')
        || username.chars().any(char::is_control)
    {
        return Err("source.username は空でなく、: と制御文字を含まないこと".into());
    }
    let password_file = s_field(v, "password_file")?.unwrap_or_default();
    if password_file.is_empty() {
        return Err(
            "source.password_file が要ります（0600 のファイル。リポジトリの外に置く）".into(),
        );
    }
    if !boolean(v, "tls_verify", true)? {
        return Err(
            "source.tls_verify: false は使えません（証明書を確かめない接続は非推奨のため拒否）"
                .into(),
        );
    }
    let state_file = s_field(v, "state_file")?;
    if state_file.as_deref().is_some_and(str::is_empty) {
        return Err("source.state_file が空（書かないか、パスを書く）".into());
    }
    let curl_path = s_field(v, "curl_path")?.unwrap_or_else(|| "curl".into());
    if curl_path.is_empty() {
        return Err("source.curl_path が空".into());
    }
    let transport = match s_field(v, "transport")?.as_deref() {
        None | Some("python") => Transport::Python,
        Some("curl") => Transport::Curl,
        Some(_) => return Err("source.transport は \"python\" か \"curl\"".into()),
    };
    let python_path = s_field(v, "python_path")?.unwrap_or_else(|| "/usr/bin/python3".into());
    if python_path.is_empty() {
        return Err("source.python_path が空".into());
    }
    Ok(ImapCfg {
        transport,
        python_path,
        host,
        port: ranged(v, "port", 993, 1, 65535)?,
        mailbox,
        username,
        password_file,
        poll_interval_secs: ranged(v, "poll_interval_secs", 120, 30, 86400)?,
        fetch_max_bytes: ranged(v, "fetch_max_bytes", 262_144, 1024, 10 * 1024 * 1024)?,
        max_per_poll: ranged(v, "max_per_poll", 20, 1, 200)?,
        curl_path,
        connect_timeout: ranged(v, "connect_timeout", 15, 1, 120)?,
        max_time: ranged(v, "max_time", 60, 5, 600)?,
        auth_fail_limit: ranged(v, "auth_fail_limit", 5, 1, 50)?,
        state_file,
    })
}

/// `--check-config` 用（ホスト名・ユーザー名・パスは出さない）
pub fn describe(c: &ImapCfg) -> String {
    format!(
        "取り口: IMAP（{}、imaps のみ、host: set、port {}、mailbox: set、username: set、間隔 {} 秒、1 通 {} バイトまで、1 回 {} 通まで、接続 {} 秒・全体 {} 秒、TLS の検証 あり、認証の失敗 {} 回続いたら止める、状態ファイル: {}）",
        match c.transport {
            Transport::Python => "python の imaplib",
            Transport::Curl => "curl（FETCH の中身は取れない。確かめ用）",
        },
        c.port, c.poll_interval_secs, c.fetch_max_bytes, c.max_per_poll, c.connect_timeout, c.max_time, c.auth_fail_limit,
        if c.state_file.is_some() { "set" } else { "なし（メモリだけ）" }
    )
}

/// パスワードのファイル: あること・ふつうのファイル・グループと他人が読めない（0600 など）こと
pub fn check_password_file(path: &str) -> Result<(), &'static str> {
    use std::os::unix::fs::PermissionsExt;
    let m = std::fs::metadata(path).map_err(|_| "パスワードのファイルが無いか読めない")?;
    if !m.is_file() {
        return Err("パスワードのファイルがふつうのファイルでない");
    }
    if m.permissions().mode() & 0o077 != 0 {
        return Err("パスワードのファイルの権限が緩い（chmod 600 にしてください）");
    }
    Ok(())
}

/// パスワードを読む（末尾の改行 1 つを除く。空・制御文字は拒否）
pub fn read_password(path: &str) -> Result<String, &'static str> {
    check_password_file(path)?;
    let s = std::fs::read_to_string(path).map_err(|_| "パスワードのファイルが読めない")?;
    let s = s.strip_suffix('\n').unwrap_or(&s);
    let s = s.strip_suffix('\r').unwrap_or(s);
    if s.is_empty() {
        return Err("パスワードが空");
    }
    if s.chars().any(char::is_control) {
        return Err("パスワードに改行・制御文字がある（使えない）");
    }
    Ok(s.to_string())
}

/// curl の設定ファイルの引用符の中に入れる形（`\` と `"` を逃がす。制御文字は呼ぶ前に拒否済み）
pub fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        if c == '\\' || c == '"' {
            o.push('\\');
        }
        o.push(c);
    }
    o.push('"');
    o
}

/// 送ってよい IMAP のコマンド（これ以外は作れない）
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    Examine,
    /// `UID SEARCH UID <n>:*`（前回の続き。起動時・`--dry-run` には使わない）
    SearchFrom(u64),
    /// r106: `UID SEARCH UID <a>:<b>`（両端のある範囲。起動時の「直近 N 通」）
    SearchRange(u64, u64),
    Fetch(u64),
}

/// 許可のリスト（`EXAMINE <mailbox>`・`UID SEARCH UID <n>:*`・`UID SEARCH UID <a>:<b>`・`UID FETCH <n> (UID BODY.PEEK[]<0.<N>>)`）
pub fn allowed(cmd: &str) -> bool {
    let w: Vec<&str> = cmd.split(' ').collect();
    let num = |s: &str| !s.is_empty() && s.len() <= 20 && s.chars().all(|c| c.is_ascii_digit());
    match w.as_slice() {
        ["EXAMINE", m] => {
            !m.is_empty()
                && m.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
        }
        ["UID", "SEARCH", "UID", r] => match r.split_once(':') {
            Some((a, "*")) => num(a),
            Some((a, b)) => num(a) && num(b),
            None => false,
        },
        ["UID", "FETCH", n, "(UID", b] => {
            num(n)
                && b.strip_prefix("BODY.PEEK[]<0.")
                    .and_then(|x| x.strip_suffix(">)"))
                    .is_some_and(num)
        }
        _ => false,
    }
}

impl Cmd {
    pub fn render(&self, c: &ImapCfg) -> String {
        let s = match self {
            Cmd::Examine => format!("EXAMINE {}", c.mailbox),
            Cmd::SearchFrom(n) => format!("UID SEARCH UID {n}:*"),
            Cmd::SearchRange(a, b) => format!("UID SEARCH UID {a}:{b}"),
            Cmd::Fetch(n) => format!("UID FETCH {n} (UID BODY.PEEK[]<0.{}>)", c.fetch_max_bytes),
        };
        assert!(allowed(&s), "許可していない IMAP のコマンド");
        s
    }
}

/// curl へ標準入力で渡す設定（1 回の curl で、同じ接続のままコマンドを順に送る。`next` で区切る）
pub fn curl_config(c: &ImapCfg, password: &str, cmds: &[Cmd]) -> String {
    let url = format!("imaps://{}:{}/", c.host, c.port);
    let user = quote(&format!("{}:{}", c.username, password));
    let mut o = String::new();
    for (i, cmd) in cmds.iter().enumerate() {
        if i > 0 {
            o.push_str("next\n");
        }
        o.push_str(&format!(
            "url = {}\nuser = {user}\nrequest = {}\nconnect-timeout = {}\nmax-time = {}\nsilent\nshow-error\n",
            quote(&url),
            quote(&cmd.render(c)),
            c.connect_timeout,
            c.max_time
        ));
    }
    o
}

/// curl の終了コード → 理由コード（記録用）
pub fn reason(code: i32) -> &'static str {
    match code {
        67 => "auth_failed",
        28 => "timeout",
        5..=7 => "network",
        35 | 51 | 53 | 54 | 58 | 59 | 60 | 64 | 66 | 77 | 80 | 82 | 83 | 90 | 91 => "tls",
        -1 => "curl_missing",
        // r106: curl 8.6 以降の CURLE_TOO_LARGE（応答が大きすぎる）と読める。r105 までは "protocol" と記録していた
        100 => "too_large",
        // r106: EXAMINE の応答に UIDNEXT が無い（全件の検索には切り替えない）
        1001 => "no_uidnext",
        _ => "protocol",
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurlErr {
    pub code: i32,
}

/// 子プロセスを待つ上限に足す余裕（秒）。curl / python 自身の時間切れより少し長くして回収する
const CHILD_TIMEOUT_MARGIN_SECS: u64 = 10;

fn child_limit(c: &ImapCfg) -> u64 {
    (c.max_per_poll as u64 + 2) * (c.fetch_max_bytes as u64 + 4096) + 1024 * 1024
}

fn child_timeout(c: &ImapCfg) -> Duration {
    Duration::from_secs(u64::from(c.max_time) + CHILD_TIMEOUT_MARGIN_SECS)
}

/// 子プロセスへ標準入力を渡し、標準出力を上限まで読みつつ時間上限付きで待つ。
/// 書き込み・読み込みは別スレッドで行い、詰まらないようにする。時間切れなら kill して回収し 28（timeout）を返す
fn run_child(
    mut ch: Child,
    input: Vec<u8>,
    limit: u64,
    timeout: Duration,
) -> Result<Vec<u8>, CurlErr> {
    if let Some(mut i) = ch.stdin.take() {
        std::thread::spawn(move || {
            let _ = i.write_all(&input);
        });
    }
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(o) = ch.stdout.take() {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = o.take(limit).read_to_end(&mut out);
            let _ = tx.send(out);
        });
    } else {
        let _ = tx.send(Vec::new());
    }
    let started = Instant::now();
    let st = loop {
        match ch.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                let Some(rem) = timeout.checked_sub(started.elapsed()) else {
                    let _ = ch.kill();
                    let _ = ch.wait();
                    return Err(CurlErr { code: 28 });
                };
                if rem.is_zero() {
                    let _ = ch.kill();
                    let _ = ch.wait();
                    return Err(CurlErr { code: 28 });
                }
                std::thread::sleep(rem.min(Duration::from_millis(20)));
            }
            Err(_) => {
                let _ = ch.kill();
                let _ = ch.wait();
                return Err(CurlErr { code: -1 });
            }
        }
    };
    match st.code() {
        Some(0) => rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| CurlErr { code: 28 }),
        Some(n) => Err(CurlErr { code: n }),
        None => Err(CurlErr { code: -2 }),
    }
}

/// curl を呼ぶ。argv は `-q -K -` だけ。標準エラーは捨てる。標準出力は上限まで読む
pub fn run_curl(c: &ImapCfg, password: &str, cmds: &[Cmd]) -> Result<Vec<u8>, CurlErr> {
    let conf = curl_config(c, password, cmds);
    let ch = Command::new(&c.curl_path)
        .args(["-q", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove("CURL_HOME")
        .spawn()
        .map_err(|_| CurlErr { code: -1 })?;
    run_child(ch, conf.into_bytes(), child_limit(c), child_timeout(c))
}

/// 2026-11-11: python の取り口へ標準入力で渡す JSON（コマンドは許可のリストを通したもの）
pub fn python_request(c: &ImapCfg, password: &str, cmds: &[Cmd]) -> String {
    serde_json::json!({
        "host": c.host,
        "port": c.port,
        "user": c.username,
        "password": password,
        "mailbox": c.mailbox,
        "connect_timeout": c.connect_timeout,
        "max_time": c.max_time,
        "cmds": cmds.iter().map(|x| x.render(c)).collect::<Vec<_>>(),
    })
    .to_string()
}

/// 2026-11-11: python の imaplib で呼ぶ。argv は `-I -c <imap_helper.py>` だけ（秘密・接続先は標準入力）。
/// 標準エラーは捨てる。標準出力は上限まで読む。終わりのコードは curl の番号に寄せてある
pub fn run_python(c: &ImapCfg, password: &str, cmds: &[Cmd]) -> Result<Vec<u8>, CurlErr> {
    let req = python_request(c, password, cmds);
    let ch = Command::new(&c.python_path)
        .args(["-I", "-c", HELPER_PY])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONSTARTUP")
        .spawn()
        .map_err(|_| CurlErr { code: -1 })?;
    run_child(ch, req.into_bytes(), child_limit(c), child_timeout(c))
}

fn bracket_num(out: &str, key: &str) -> Option<u64> {
    let i = out.find(&format!("[{key} "))?;
    out[i + key.len() + 2..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

/// EXAMINE の応答から (UIDVALIDITY, UIDNEXT)
pub fn parse_examine(out: &[u8]) -> (Option<u64>, Option<u64>) {
    let s = String::from_utf8_lossy(&out[..out.len().min(64 * 1024)]);
    (bracket_num(&s, "UIDVALIDITY"), bracket_num(&s, "UIDNEXT"))
}

/// EXAMINE の応答の `* n EXISTS`（今あるメールの数。記録用）
pub fn parse_exists(out: &[u8]) -> Option<u64> {
    let s = String::from_utf8_lossy(&out[..out.len().min(64 * 1024)]);
    s.lines().find_map(|l| {
        let r = l.trim_end().strip_prefix("* ")?.strip_suffix(" EXISTS")?;
        r.parse().ok()
    })
}

/// r106: 状態ファイルの読み取りの結果（記録用）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StateLoad {
    /// `state_file` を書いていない（メモリだけ）
    Off,
    /// 引き継いだ (UIDVALIDITY, 最後の UID)
    Loaded(u64, u64),
    Missing,
    /// 読めない・形が違う・別の口座（ホスト・ユーザー・メールボックス）のもの
    Broken,
}

/// r106: 起動時の「直近 N 通」を探す範囲の幅（max_per_poll の何倍か）
pub const RECENT_WIDEN: [u64; 4] = [1, 4, 16, 64];

const STATE_HEAD: &str = "desk-companion-mail-imap v1";

/// 状態ファイルに書く口座の印（ホスト・ポート・ユーザー名・メールボックスの FNV。値そのものは書かない）
pub fn account_key(c: &ImapCfg) -> String {
    format!(
        "{:016x}",
        crate::fnv(format!("{}\0{}\0{}\0{}", c.host, c.port, c.username, c.mailbox).as_bytes())
    )
}

/// 状態ファイルの 1 行（`desk-companion-mail-imap v1 key=… uidvalidity=… last=…`）
pub fn state_line(key: &str, validity: u64, last: u64) -> String {
    format!("{STATE_HEAD} key={key} uidvalidity={validity} last={last}\n")
}

/// 状態ファイルを読む。おかしければ `Broken`（呼ぶ側は UIDNEXT から始める）
pub fn load_state(path: &str, key: &str) -> StateLoad {
    let mut buf = Vec::new();
    match std::fs::File::open(path) {
        Ok(f) => {
            if f.take(4096).read_to_end(&mut buf).is_err() {
                return StateLoad::Broken;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return StateLoad::Missing,
        Err(_) => return StateLoad::Broken,
    }
    let Ok(t) = std::str::from_utf8(&buf) else {
        return StateLoad::Broken;
    };
    let Some(rest) = t.trim_end().strip_prefix(STATE_HEAD) else {
        return StateLoad::Broken;
    };
    let w: Vec<&str> = rest.split_whitespace().collect();
    let num = |s: &str, p: &str| s.strip_prefix(p).and_then(|x| x.parse::<u64>().ok());
    match w.as_slice() {
        [k, v, l] if k.strip_prefix("key=") == Some(key) => {
            match (num(v, "uidvalidity="), num(l, "last=")) {
                (Some(v), Some(l)) if v > 0 => StateLoad::Loaded(v, l),
                _ => StateLoad::Broken,
            }
        }
        _ => StateLoad::Broken,
    }
}

/// 状態ファイルを書く（同じフォルダの一時ファイルに 0600 で書いて置き換える。フォルダが無ければ 0700 で作る）
pub fn save_state(path: &str, key: &str, validity: u64, last: u64) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let p = std::path::Path::new(path);
    if let Some(d) = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty() && !d.exists())
    {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(d)?;
    }
    let mut tmp = p.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    let r = f
        .write_all(state_line(key, validity, last).as_bytes())
        .and_then(|_| f.sync_all())
        .and_then(|_| std::fs::rename(&tmp, p));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// `* SEARCH 1 2 3` の UID（数でないものは捨てる。最大 100000 個）
pub fn parse_search(out: &[u8]) -> Vec<u64> {
    let mut v = Vec::new();
    for line in out.split(|b| *b == b'\n') {
        let l = String::from_utf8_lossy(line);
        if let Some(r) = l.trim_end().strip_prefix("* SEARCH") {
            v.extend(r.split_whitespace().filter_map(|x| x.parse::<u64>().ok()));
        }
        if v.len() > 100_000 {
            break;
        }
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// `* n FETCH (UID u BODY[]<0> {len}` の後の len バイトを (UID, バイト列) で取り出す
pub fn parse_fetch(out: &[u8], max: usize) -> Vec<(u64, Vec<u8>)> {
    let mut res = Vec::new();
    let mut pos = 0;
    while pos < out.len() {
        let Some(nl) = out[pos..].iter().position(|b| *b == b'\n').map(|x| pos + x) else {
            break;
        };
        let line = String::from_utf8_lossy(&out[pos..nl]).to_string();
        let mut next = nl + 1;
        let t = line.trim_end_matches('\r');
        if t.starts_with("* ") && t.contains(" FETCH (") && t.ends_with('}') {
            let uid = t
                .split_once("UID ")
                .and_then(|(_, r)| r.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|x| x.parse::<u64>().ok());
            let len = t
                .rsplit_once('{')
                .and_then(|(_, r)| r.trim_end_matches('}').parse::<usize>().ok());
            if let (Some(u), Some(n)) = (uid, len) {
                if n <= max && next + n <= out.len() {
                    res.push((u, out[next..next + n].to_vec()));
                    next += n;
                } else {
                    // 長さがおかしい: 残りは読まない
                    break;
                }
            }
        }
        pos = next;
    }
    res
}

/// 1 回の見回りの結果（記録用。中身は入れない）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    /// まだ時間でない
    Idle,
    Ok,
    /// 起動時（または UIDVALIDITY の変化）: 今ある分を既読にした
    Baseline,
    UidValidityChanged,
    /// curl の失敗（理由コード・終了コード）。次は伸ばす
    Failed(&'static str, i32),
    /// 認証の失敗が続いたので止めた（1 回だけ返す）
    StoppedAuth,
    Stopped,
}

pub struct ImapSource {
    pub cfg: ImapCfg,
    password: String,
    /// (UIDVALIDITY, 最後に見た UID)
    pub state: Option<(u64, u64)>,
    pub errs: u32,
    pub auth_errs: u32,
    pub stopped: bool,
    pub next_at: f64,
    /// r106: 起動時に状態ファイルを読んだ結果（記録用）
    pub state_load: StateLoad,
    /// r106: 状態ファイルを書けなかった回数（記録用。見回りは続ける）
    pub save_errors: u32,
    key: String,
}

impl ImapSource {
    pub fn new(cfg: ImapCfg) -> Result<Self, &'static str> {
        let password = read_password(&cfg.password_file)?;
        let key = account_key(&cfg);
        let state_load = match &cfg.state_file {
            None => StateLoad::Off,
            Some(p) => load_state(p, &key),
        };
        let state = match state_load {
            StateLoad::Loaded(v, l) => Some((v, l)),
            _ => None,
        };
        Ok(Self {
            cfg,
            password,
            state,
            errs: 0,
            auth_errs: 0,
            stopped: false,
            next_at: f64::NEG_INFINITY,
            state_load,
            save_errors: 0,
            key,
        })
    }

    fn call(&self, cmds: &[Cmd]) -> Result<Vec<u8>, CurlErr> {
        match self.cfg.transport {
            Transport::Python => run_python(&self.cfg, &self.password, cmds),
            Transport::Curl => run_curl(&self.cfg, &self.password, cmds),
        }
    }

    /// 状態を変え、変わったら状態ファイルに書く
    fn set_state(&mut self, s: (u64, u64)) {
        if self.state == Some(s) {
            return;
        }
        self.state = Some(s);
        if let Some(p) = &self.cfg.state_file {
            if save_state(p, &self.key, s.0, s.1).is_err() {
                self.save_errors += 1;
            }
        }
    }

    fn fail(&mut self, e: CurlErr, now: f64) -> Status {
        self.errs += 1;
        let back =
            (self.cfg.poll_interval_secs as f64 * f64::from(1u32 << self.errs.min(10))).min(900.0);
        self.next_at = now + back.max(self.cfg.poll_interval_secs as f64);
        let r = reason(e.code);
        if r == "auth_failed" {
            self.auth_errs += 1;
            if self.auth_errs >= self.cfg.auth_fail_limit {
                self.stopped = true;
                return Status::StoppedAuth;
            }
        } else {
            self.auth_errs = 0;
        }
        Status::Failed(r, e.code)
    }

    fn found(&self, uid: u64, validity: u64, raw: Vec<u8>) -> Found {
        Found {
            path: std::path::PathBuf::from(format!("imap-uid-{uid}")),
            key: crate::fnv(format!("imap:{validity}:{uid}").as_bytes()),
            raw,
        }
    }

    /// r106: `EXAMINE` だけを送り、(UIDVALIDITY, UIDNEXT, EXISTS)。UIDNEXT が無ければ失敗（1001）にする
    fn examine(&self) -> Result<(u64, u64, Option<u64>), CurlErr> {
        let out = self.call(&[Cmd::Examine])?;
        match parse_examine(&out) {
            (Some(v), Some(n)) => Ok((v, n, parse_exists(&out))),
            (None, _) => Err(CurlErr { code: 1000 }),
            (Some(_), None) => Err(CurlErr { code: 1001 }),
        }
    }

    /// r106: UIDNEXT の手前の直近 `max_per_poll` 通の UID。`UID SEARCH UID a:b`（両端のある範囲）で、幅を
    /// max_per_poll → 4 倍 → 16 倍 → 64 倍と広げ、足りたらやめる（UID が飛び飛びでも探せる。全件は検索しない）
    fn recent(&self, uidnext: u64) -> Result<Vec<u64>, CurlErr> {
        let top = uidnext.saturating_sub(1);
        let n = u64::from(self.cfg.max_per_poll);
        let mut uids: Vec<u64> = vec![];
        for mul in RECENT_WIDEN {
            if top == 0 {
                break;
            }
            let from = top.saturating_sub(n * mul - 1).max(1);
            let out = self.call(&[Cmd::Examine, Cmd::SearchRange(from, top)])?;
            uids = parse_search(&out)
                .into_iter()
                .filter(|u| (from..=top).contains(u))
                .collect();
            if uids.len() as u64 >= n || from == 1 {
                break;
            }
        }
        let k = uids.len().saturating_sub(n as usize);
        Ok(uids[k..].to_vec())
    }

    /// UID ごとに先頭だけを取る（取れなかったものは `unreadable` に数える）
    fn fetch(&self, uids: &[u64], validity: u64, c: &mut Counts) -> Result<Vec<Found>, CurlErr> {
        let mut cmds = vec![Cmd::Examine];
        cmds.extend(uids.iter().map(|u| Cmd::Fetch(*u)));
        let out = self.call(&cmds)?;
        let got = parse_fetch(&out, self.cfg.fetch_max_bytes as usize + 16);
        let mut res = Vec::new();
        for u in uids {
            match got.iter().find(|(g, _)| g == u) {
                Some((_, raw)) => {
                    if raw.len() >= self.cfg.fetch_max_bytes as usize {
                        c.too_big += 1;
                    }
                    c.new += 1;
                    res.push(self.found(*u, validity, raw.clone()));
                }
                None => c.unreadable += 1,
            }
        }
        Ok(res)
    }

    /// 見回る。`force` は時間を待たない（`--once`）。`skip_existing` は初回に今ある分を既読にする
    pub fn poll(
        &mut self,
        now: f64,
        force: bool,
        skip_existing: bool,
    ) -> (Vec<Found>, Counts, Status) {
        let mut c = Counts::default();
        if self.stopped {
            return (vec![], c, Status::Stopped);
        }
        if !force && now < self.next_at {
            return (vec![], c, Status::Idle);
        }
        self.next_at = now + self.cfg.poll_interval_secs as f64;
        let Some((_, last)) = self.state else {
            return self.start(now, skip_existing);
        };
        let out = match self.call(&[Cmd::Examine, Cmd::SearchFrom(last + 1)]) {
            Ok(o) => o,
            Err(e) => return (vec![], c, self.fail(e, now)),
        };
        self.errs = 0;
        self.auth_errs = 0;
        let (validity, uidnext) = parse_examine(&out);
        let Some(validity) = validity else {
            return (vec![], c, self.fail(CurlErr { code: 1000 }, now));
        };
        let uids = parse_search(&out);
        if self.state.is_some_and(|(v, _)| v != validity) {
            let max_seen = uids
                .last()
                .copied()
                .unwrap_or(0)
                .max(uidnext.map(|n| n.saturating_sub(1)).unwrap_or(0));
            self.set_state((validity, max_seen));
            return (vec![], c, Status::UidValidityChanged);
        }
        let new: Vec<u64> = uids
            .into_iter()
            .filter(|u| *u > last)
            .take(self.cfg.max_per_poll as usize)
            .collect();
        c.files = new.len();
        if new.is_empty() {
            return (vec![], c, Status::Ok);
        }
        let res = match self.fetch(&new, validity, &mut c) {
            Ok(r) => r,
            Err(e) => return (vec![], c, self.fail(e, now)),
        };
        // 取れなかった UID も進める（同じものを何度も取りに行かない）
        self.set_state((validity, *new.last().unwrap()));
        (res, c, Status::Ok)
    }

    /// r106: 状態が無いとき（起動時・状態ファイルが無い・壊れている）。`EXAMINE` の UIDNEXT を基準にする。
    /// `skip_existing` なら今ある分を既読にするだけ。そうでなければ直近 `max_per_poll` 通だけを判定する（それより前は流さない）
    fn start(&mut self, now: f64, skip_existing: bool) -> (Vec<Found>, Counts, Status) {
        let mut c = Counts::default();
        let (validity, uidnext, exists) = match self.examine() {
            Ok(x) => x,
            Err(e) => return (vec![], c, self.fail(e, now)),
        };
        self.errs = 0;
        self.auth_errs = 0;
        let top = uidnext.saturating_sub(1);
        if skip_existing {
            c.files = exists.unwrap_or(0) as usize;
            self.set_state((validity, top));
            return (vec![], c, Status::Baseline);
        }
        let pick = match self.recent(uidnext) {
            Ok(p) => p,
            Err(e) => return (vec![], c, self.fail(e, now)),
        };
        c.files = pick.len();
        let res = if pick.is_empty() {
            vec![]
        } else {
            match self.fetch(&pick, validity, &mut c) {
                Ok(r) => r,
                Err(e) => return (vec![], c, self.fail(e, now)),
            }
        };
        let last = pick.last().copied().unwrap_or(0).max(top);
        self.set_state((validity, last));
        (res, c, Status::Ok)
    }

    /// `--dry-run`: 状態を使わず（書かず）、UIDNEXT の手前の直近 `max_per_poll` 通を取って判定する（r106: 全件は検索しない）
    /// 2026-11-11: 数（読めなかった分を含む）も返す（今までは捨てていて、中身が取れなくても「計 0 通」とだけ出た）
    pub fn dry(&mut self) -> Result<(Vec<Found>, Counts), CurlErr> {
        let (validity, uidnext, _) = self.examine()?;
        let pick = self.recent(uidnext)?;
        let mut c = Counts::default();
        if pick.is_empty() {
            return Ok((vec![], c));
        }
        let f = self.fetch(&pick, validity, &mut c)?;
        Ok((f, c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ImapCfg {
        parse_cfg(&serde_json::json!({"type":"imap","url_host":"imap.example.invalid","username":"u","password_file":"/x"}))
            .unwrap()
    }

    #[test]
    fn python_is_the_default_and_gets_only_allowed_commands() {
        let c = cfg();
        assert_eq!(
            (c.transport, c.python_path.as_str()),
            (Transport::Python, "/usr/bin/python3")
        );
        let base = serde_json::json!({"type":"imap","url_host":"h.example.invalid","username":"u","password_file":"/x","transport":"curl"});
        assert_eq!(parse_cfg(&base).unwrap().transport, Transport::Curl);
        let mut b = base.clone();
        b["transport"] = "telnet".into();
        assert!(parse_cfg(&b).is_err());
        let r: serde_json::Value = serde_json::from_str(&python_request(
            &c,
            "p\"w",
            &[Cmd::Examine, Cmd::SearchRange(3, 9), Cmd::Fetch(9)],
        ))
        .unwrap();
        assert_eq!(r["password"], "p\"w");
        let cmds: Vec<&str> = r["cmds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        assert_eq!(
            cmds,
            [
                "EXAMINE INBOX",
                "UID SEARCH UID 3:9",
                "UID FETCH 9 (UID BODY.PEEK[]<0.262144>)"
            ]
        );
        assert!(cmds.iter().all(|x| allowed(x)));
        // 中身は python の作った長さで読み、中の `{3}` や `)` の行に惑わされない
        let body = b"Subject: x\r\n\r\nhi {3}\r\n)\r\n";
        let mut out = b"* OK [UIDNEXT 10]\r\n".to_vec();
        out.extend(format!("* 0 FETCH (UID 9 BODY[]<0> {{{}}}\r\n", body.len()).as_bytes());
        out.extend(body);
        out.extend(b")\r\n* 0 FETCH (UID 8 BODY[]<0> {2}\r\nok)\r\n");
        let got = parse_fetch(&out, 1024);
        assert_eq!(got, vec![(9, body.to_vec()), (8, b"ok".to_vec())]);
    }

    #[test]
    fn config_rules() {
        let c = cfg();
        assert_eq!(
            (
                c.port,
                c.mailbox.as_str(),
                c.poll_interval_secs,
                c.fetch_max_bytes,
                c.max_per_poll
            ),
            (993, "INBOX", 120, 262_144, 20)
        );
        let bad = |j: serde_json::Value| parse_cfg(&j).unwrap_err();
        let base = serde_json::json!({"type":"imap","url_host":"h.example.invalid","username":"u","password_file":"/x"});
        let with = |k: &str, v: serde_json::Value| {
            let mut b = base.clone();
            b[k] = v;
            b
        };
        assert!(bad(with("url_host", "imap://h.example.invalid".into())).contains("スキーム"));
        assert!(bad(with("url_host", "h.example.invalid/x".into())).contains("ホスト名"));
        assert!(bad(with("tls_verify", false.into())).contains("拒否"));
        assert!(bad(with("poll_interval_secs", 10.into())).contains("30"));
        assert!(bad(with("port", 0.into())).contains("1〜65535"));
        assert!(bad(with("max_per_poll", 0.into())).contains("max_per_poll"));
        assert!(bad(with("username", "a:b".into())).contains("username"));
        assert!(bad(with("mailbox", "受信".into())).contains("mailbox"));
        assert!(bad(with("password", "x".into())).contains("書かないで"));
        assert!(bad(with("state_file", "".into())).contains("state_file"));
        assert!(bad(with("state_file", 1.into())).contains("state_file"));
        assert_eq!(
            parse_cfg(&with("state_file", "/s/x".into()))
                .unwrap()
                .state_file
                .as_deref(),
            Some("/s/x")
        );
        assert_eq!(c.state_file, None);
        let e = bad(with("url_host", "secret-host.example.invalid:9".into()));
        assert!(!e.contains("secret-host"), "{e}");
        assert!(!describe(&c).contains("example"));
    }

    #[test]
    fn whitelist() {
        for ok in [
            "EXAMINE INBOX",
            "UID SEARCH UID 5:*",
            "UID SEARCH UID 3:22",
            "UID FETCH 7 (UID BODY.PEEK[]<0.262144>)",
        ] {
            assert!(allowed(ok), "{ok}");
        }
        for bad in [
            "SELECT INBOX",
            "UID FETCH 7 (UID BODY[]<0.10>)",
            "UID FETCH 7 (UID BODY.PEEK[]<0.10>) ",
            "UID STORE 7 +FLAGS (\\Seen)",
            "STORE 1 +FLAGS (\\Deleted)",
            "EXPUNGE",
            "UID COPY 1 Trash",
            "DELETE INBOX",
            "SEARCH UNSEEN",
            "UID SEARCH UID 1:*\r\nA1 EXPUNGE",
            "EXAMINE INBOX\r\nEXPUNGE",
            "UID FETCH 1:* (UID BODY.PEEK[]<0.10>)",
            "UID SEARCH UID 5",
            "UID SEARCH UID *:5",
            "UID SEARCH UID 1:2:3",
            "UID SEARCH UID 1:x",
            "UID SEARCH UID 1,2:*",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
        let c = cfg();
        assert_eq!(
            Cmd::Fetch(3).render(&c),
            "UID FETCH 3 (UID BODY.PEEK[]<0.262144>)"
        );
    }

    #[test]
    fn quoting_and_config_text() {
        assert_eq!(quote(r#"a"b\c"#), r#""a\"b\\c""#);
        let c = cfg();
        let t = curl_config(&c, r#"p"w\d:x y"#, &[Cmd::Examine, Cmd::SearchFrom(1)]);
        assert!(t.contains(r#"user = "u:p\"w\\d:x y""#), "{t}");
        assert!(t.contains("url = \"imaps://imap.example.invalid:993/\""));
        assert_eq!(t.matches("next\n").count(), 1);
        assert!(!t.contains("insecure") && !t.contains("-k"));
    }

    #[test]
    fn parsers_survive_garbage() {
        let ex =
            b"* FLAGS ()\r\n* OK [UIDVALIDITY 42] x\r\n* OK [UIDNEXT 9] y\r\n* SEARCH 3 8 x 5\r\n";
        assert_eq!(parse_examine(ex), (Some(42), Some(9)));
        assert_eq!(parse_search(ex), vec![3, 5, 8]);
        let f = b"* 1 FETCH (UID 8 BODY[]<0> {5}\r\nHELLO)\r\n* 2 FETCH (UID 9 BODY[]<0> {3}\r\nabc)\r\n";
        assert_eq!(
            parse_fetch(f, 100),
            vec![(8, b"HELLO".to_vec()), (9, b"abc".to_vec())]
        );
        assert!(parse_fetch(b"* 1 FETCH (UID 8 BODY[]<0> {999}\r\nab", 2000).is_empty());
        assert!(
            parse_fetch(b"* 1 FETCH (UID 8 BODY[]<0> {99999999999999999999}\r\n", 10).is_empty()
        );
        assert_eq!(parse_examine(b"\xff\xfe[UIDVALIDITY x]"), (None, None));
        assert!(parse_search(b"* SEARCH -1 abc 99999999999999999999999").is_empty());
        assert_eq!(reason(67), "auth_failed");
        assert_eq!(reason(28), "timeout");
        assert_eq!(reason(7), "network");
        assert_eq!(reason(60), "tls");
        assert_eq!(reason(100), "too_large");
        assert_eq!(reason(1001), "no_uidnext");
        assert_eq!(reason(1000), "protocol");
        assert_eq!(parse_exists(b"* FLAGS ()\r\n* 1234 EXISTS\r\n"), Some(1234));
        assert_eq!(parse_exists(b"* x EXISTS\r\n"), None);
    }

    #[test]
    fn state_file_format() {
        let d = std::env::temp_dir().join(format!("mailimap-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("sub/state");
        let ps = p.to_str().unwrap();
        let c = cfg();
        let k = account_key(&c);
        assert_eq!(k.len(), 16);
        assert!(!k.contains("example") && !k.contains('u'));
        assert_eq!(load_state(ps, &k), StateLoad::Missing);
        save_state(ps, &k, 42, 7).unwrap();
        assert_eq!(load_state(ps, &k), StateLoad::Loaded(42, 7));
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&p), 0o600);
        assert_eq!(mode(p.parent().unwrap()), 0o700);
        // 別の口座の状態は使わない
        let mut c2 = c.clone();
        c2.mailbox = "Archive".into();
        assert_ne!(account_key(&c2), k);
        assert_eq!(load_state(ps, &account_key(&c2)), StateLoad::Broken);
        for bad in [
            "",
            "garbage",
            "desk-companion-mail-imap v1 key=x uidvalidity=1 last=2",
            &format!("desk-companion-mail-imap v1 key={k} uidvalidity=0 last=2"),
            &format!("desk-companion-mail-imap v1 key={k} uidvalidity=1 last=-2"),
            &format!("desk-companion-mail-imap v2 key={k} uidvalidity=1 last=2"),
            &format!("desk-companion-mail-imap v1 key={k} uidvalidity=1"),
        ] {
            std::fs::write(&p, bad).unwrap();
            assert_eq!(load_state(ps, &k), StateLoad::Broken, "{bad:?}");
        }
        std::fs::write(&p, b"\xff\xfe").unwrap();
        assert_eq!(load_state(ps, &k), StateLoad::Broken);
        // 緩い権限の古いファイルも、書き直すと 0600 になる
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        save_state(ps, &k, 42, 9).unwrap();
        assert_eq!(mode(&p), 0o600);
        assert!(!d.join("sub/state.tmp").exists());
        // フォルダのパスは読めない（Broken）、書けない（Err）
        assert_eq!(load_state(d.to_str().unwrap(), &k), StateLoad::Broken);
        assert!(save_state(d.join("sub").to_str().unwrap(), &k, 1, 1).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn child_timeout_kills_hanging_process_and_returns_28() {
        let c = cfg();
        assert_eq!(
            child_timeout(&c),
            Duration::from_secs(u64::from(c.max_time) + CHILD_TIMEOUT_MARGIN_SECS)
        );
        let ch = Command::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let t0 = Instant::now();
        let r = run_child(ch, b"hello".to_vec(), 1024, Duration::from_millis(200));
        assert_eq!(r, Err(CurlErr { code: 28 }));
        assert_eq!(reason(28), "timeout");
        assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
    }

    #[test]
    fn child_io_does_not_deadlock_on_large_pipes_and_respects_limit() {
        // 標準入力を読まずに止まる子へ大きな入力を渡しても書き込みで詰まらず時間切れで戻れる
        let ch = Command::new("/bin/sh")
            .args(["-c", "sleep 30"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let big = vec![b'x'; 512 * 1024];
        let t0 = Instant::now();
        let r = run_child(ch, big, 1024, Duration::from_millis(200));
        assert_eq!(r, Err(CurlErr { code: 28 }));
        assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());

        // パイプ容量を超える標準入力・標準出力の同時やり取りでも詰まらず全量取れる
        let ch = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let payload = vec![b'a'; 256 * 1024];
        let got = run_child(ch, payload.clone(), 512 * 1024, Duration::from_secs(5)).unwrap();
        assert_eq!(got, payload);

        // 標準出力の上限を超えた分は切る
        let ch = Command::new("/bin/sh")
            .args(["-c", "printf 0123456789abcdef"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let got = run_child(ch, Vec::new(), 10, Duration::from_secs(5)).unwrap();
        assert_eq!(got, b"0123456789");

        // 0 以外の終了コードはそのまま返す
        let ch = Command::new("/bin/sh")
            .args(["-c", "exit 67"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        assert_eq!(
            run_child(ch, Vec::new(), 1024, Duration::from_secs(5)),
            Err(CurlErr { code: 67 })
        );
    }
}
