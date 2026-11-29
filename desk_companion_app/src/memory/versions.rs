//! 版の層（`DIR/versions/`。objects・`runs.jsonl`・`pins.json`・`archive/`・排他ロック・起動時の後始末）。
//!
//! - フォルダは 0700、ファイルは 0600。緩ければ `Versions::check` で止める
//! - 中身の印は std だけで実装した SHA-256（FIPS 180-4）
//! - 書き込みは `write_verified`・`remove_verified`・`append_durable` を通し、失敗の差し込み口は `Versions::fail_after` の 1 つだけ

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::date::{civil, day_number, parse_month, parse_week};
use super::store::{make_private_dir, mode_of, open_private};

// ---------- SHA-256（std のみ、FIPS 180-4） ----------

const SHA256_H0: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

fn sha256_compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (slot, chunk) in w[..16].iter_mut().zip(block.chunks_exact(4)) {
        *slot = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (&k, &wi) in SHA256_K.iter().zip(w.iter()) {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(k)
            .wrapping_add(wi);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *s = s.wrapping_add(v);
    }
}

/// バイト列の SHA-256 を小文字 64 字の 16 進文字列で返す
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut state = SHA256_H0;
    let chunks = bytes.chunks_exact(64);
    let rem = chunks.remainder();
    for chunk in chunks {
        let mut block = [0u8; 64];
        block.copy_from_slice(chunk);
        sha256_compress(&mut state, &block);
    }
    let mut block = [0u8; 64];
    block[..rem.len()].copy_from_slice(rem);
    block[rem.len()] = 0x80;
    if rem.len() >= 56 {
        sha256_compress(&mut state, &block);
        block = [0u8; 64];
    }
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    block[56..64].copy_from_slice(&bit_len.to_be_bytes());
    sha256_compress(&mut state, &block);

    let mut out = String::with_capacity(64);
    for word in state {
        let _ = write!(out, "{word:08x}");
    }
    out
}

pub fn is_valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// ---------- 失敗の差し込み口（スレッドローカル） ----------

thread_local! {
    /// `Some(remaining)`: `1` になる呼び出しで 1 度だけ失敗させ、`None` に戻す
    static FAIL_AFTER: Cell<Option<usize>> = const { Cell::new(None) };
}

fn take_injected_failure() -> bool {
    FAIL_AFTER.with(|cell| match cell.get() {
        Some(1) => {
            cell.set(None);
            true
        }
        Some(n) if n > 1 => {
            cell.set(Some(n - 1));
            false
        }
        _ => {
            cell.set(None);
            false
        }
    })
}

/// 試験用の差し込み口: このスレッドで `write_verified`・`remove_verified`・`append_durable` を
/// 通しで数え、`n` 回目を失敗させる（`n == 0` で解除）
pub fn fail_after(n: usize) {
    FAIL_AFTER.with(|cell| cell.set((n > 0).then_some(n)));
}

// ---------- 書き込み・削除・追記 ----------

/// 書き込み・削除の直前に確かめる対象の期待状態
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expect {
    /// その sha256 の中身があること
    Sha(String),
    /// ファイルが無いこと
    Absent,
}

/// `write_verified`・`remove_verified` の誤り
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// 期待した中身・有無と異なっていた（対象は触っていない）
    Changed,
    /// そのほかの書き込み・削除・読み戻しの失敗
    Io(String),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed => f.write_str("書き換えられていた"),
            Self::Io(s) => f.write_str(s),
        }
    }
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_path_for(parent: &Path, file_name: &str) -> PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".{file_name}.dc-{}-{n}.tmp", std::process::id()))
}

/// `write_verified` が作る一時ファイル名（`.<元の名前>.dc-<pid>-<数>.tmp`）に一致するか
pub fn is_dc_temp_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    let Some(inner) = rest.strip_suffix(".tmp") else {
        return false;
    };
    let Some((orig, suffix)) = inner.rsplit_once(".dc-") else {
        return false;
    };
    if orig.is_empty() {
        return false;
    }
    let Some((pid, seq)) = suffix.split_once('-') else {
        return false;
    };
    !pid.is_empty()
        && !seq.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && seq.bytes().all(|b| b.is_ascii_digit())
}

fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

fn check_expect(path: &Path, expect: &Expect) -> Result<bool, String> {
    match expect {
        Expect::Absent => match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Ok(_) => Ok(false),
            Err(e) => Err(format!("状態を読めない: {e}")),
        },
        Expect::Sha(want) => match fs::read(path) {
            Ok(bytes) => Ok(sha256_hex(&bytes) == *want),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(format!("読めない: {e}")),
        },
    }
}

/// 一時ファイル（名前は毎回違う）→ 書き込み・fsync → `expect` 照合 → rename → 親フォルダ fsync → 読み戻し比較。
/// `fail_after` の差し込みは rename の直前で行い、対象の前の中身を残し一時ファイルも残さない
pub fn write_verified(path: &Path, body: &[u8], expect: Option<Expect>) -> Result<(), WriteError> {
    let injected_fail = take_injected_failure();
    let parent = path
        .parent()
        .ok_or_else(|| WriteError::Io("親フォルダが無い".into()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| WriteError::Io("ファイル名が不正".into()))?;
    make_private_dir(parent).map_err(|e| WriteError::Io(format!("フォルダを作れない: {e}")))?;

    let tmp = temp_path_for(parent, file_name);
    let write_res = (|| -> std::io::Result<()> {
        let mut f = open_private(&tmp, false)?;
        f.write_all(body)?;
        f.sync_all()
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(WriteError::Io(format!("書けない: {e}")));
    }

    if let Some(exp) = &expect {
        match check_expect(path, exp) {
            Ok(true) => {}
            Ok(false) => {
                let _ = fs::remove_file(&tmp);
                return Err(WriteError::Changed);
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(WriteError::Io(e));
            }
        }
    }

    if injected_fail {
        let _ = fs::remove_file(&tmp);
        return Err(WriteError::Io("読み戻しが一致しない".into()));
    }

    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(WriteError::Io(format!("置き換えられない: {e}")));
    }
    sync_dir(parent).map_err(|e| WriteError::Io(format!("フォルダを同期できない: {e}")))?;
    // rename 後に path を消すと、保管庫の対象や手順 7/8 の戻しで、
    // オーナーが書き込んだ中身や復元途中のファイルまで消える（#86 Mac レビュー M1）。
    // 読み戻しの失敗は誤りとして返し、ディスク上の今の中身は残す。
    let got = fs::read(path).map_err(|e| WriteError::Io(format!("読み戻せない: {e}")))?;
    if got != body {
        return Err(WriteError::Io("読み戻しが一致しない".into()));
    }
    Ok(())
}

/// 消す直前に `expect` を確かめてから削除し、親フォルダを fsync する
pub fn remove_verified(path: &Path, expect: Option<Expect>) -> Result<(), WriteError> {
    let injected_fail = take_injected_failure();
    if let Some(exp) = &expect {
        match check_expect(path, exp) {
            Ok(true) => {}
            Ok(false) => return Err(WriteError::Changed),
            Err(e) => return Err(WriteError::Io(e)),
        }
    }
    if injected_fail {
        return Err(WriteError::Io("消せない".into()));
    }
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if matches!(expect, Some(Expect::Sha(_))) {
                return Err(WriteError::Changed);
            }
            return Ok(());
        }
        Err(e) => return Err(WriteError::Io(format!("消せない: {e}"))),
    }
    if let Some(parent) = path.parent() {
        sync_dir(parent).map_err(|e| WriteError::Io(format!("フォルダを同期できない: {e}")))?;
    }
    Ok(())
}

/// 1 行と改行を追記し、ファイルと親フォルダを fsync する（`runs.jsonl` 用）
pub fn append_durable(path: &Path, line: &str) -> Result<(), String> {
    if take_injected_failure() {
        return Err("書けない".into());
    }
    if line.contains('\n') || line.contains('\r') {
        return Err("改行を含む行は書けない".into());
    }
    let parent = path
        .parent()
        .ok_or_else(|| "親フォルダが無い".to_string())?;
    make_private_dir(parent).map_err(|e| format!("フォルダを作れない: {e}"))?;
    let mut f = open_private(path, true).map_err(|e| format!("開けない: {e}"))?;
    let mut buf = String::with_capacity(line.len() + 1);
    buf.push_str(line);
    buf.push('\n');
    f.write_all(buf.as_bytes())
        .map_err(|e| format!("書けない: {e}"))?;
    f.sync_all().map_err(|e| format!("同期できない: {e}"))?;
    sync_dir(parent).map_err(|e| format!("フォルダを同期できない: {e}"))?;
    Ok(())
}

// ---------- runs.jsonl・pins.json・archive の形 ----------

/// `staged` 行の 1 対象の変更
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub target: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// `rolled_back` 行で上書きせず版に残した対象
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub target: String,
    pub sha: String,
}

/// 回の状態
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    Started,
    Staged,
    Applied,
    RolledBack,
    Aborted,
}

/// `runs.jsonl` の 1 行
#[derive(Debug, Clone, PartialEq)]
pub enum RunLine {
    Started {
        run: String,
        kind: String,
        at: String,
        of: Option<String>,
    },
    Staged {
        run: String,
        at: String,
        changes: Vec<Change>,
    },
    Applied {
        run: String,
        at: String,
        counts: BTreeMap<String, u64>,
    },
    RolledBack {
        run: String,
        at: String,
        kept: Vec<Kept>,
    },
    Aborted {
        run: String,
        at: String,
    },
    /// `state` を持たない行（forget / forget-done 等。状態の判定に使わない）
    Other(serde_json::Value),
}

impl RunLine {
    pub fn to_json_line(&self) -> String {
        match self {
            Self::Started { run, kind, at, of } => {
                let mut m = serde_json::Map::new();
                m.insert("run".into(), serde_json::Value::String(run.clone()));
                m.insert("kind".into(), serde_json::Value::String(kind.clone()));
                m.insert("state".into(), serde_json::Value::String("started".into()));
                m.insert("at".into(), serde_json::Value::String(at.clone()));
                if let Some(of_id) = of {
                    m.insert("of".into(), serde_json::Value::String(of_id.clone()));
                }
                serde_json::Value::Object(m).to_string()
            }
            Self::Staged { run, at, changes } => {
                let arr: Vec<serde_json::Value> = changes
                    .iter()
                    .map(|c| {
                        serde_json::json!({
                            "target": c.target,
                            "before": c.before,
                            "after": c.after,
                        })
                    })
                    .collect();
                serde_json::json!({
                    "run": run,
                    "state": "staged",
                    "at": at,
                    "changes": arr,
                })
                .to_string()
            }
            Self::Applied { run, at, counts } => serde_json::json!({
                "run": run,
                "state": "applied",
                "at": at,
                "counts": counts,
            })
            .to_string(),
            Self::RolledBack { run, at, kept } => {
                let arr: Vec<serde_json::Value> = kept
                    .iter()
                    .map(|k| serde_json::json!({"target": k.target, "sha": k.sha}))
                    .collect();
                serde_json::json!({
                    "run": run,
                    "state": "rolled_back",
                    "at": at,
                    "kept": arr,
                })
                .to_string()
            }
            Self::Aborted { run, at } => serde_json::json!({
                "run": run,
                "state": "aborted",
                "at": at,
            })
            .to_string(),
            Self::Other(v) => v.to_string(),
        }
    }

    pub fn from_value(v: serde_json::Value) -> Result<Self, String> {
        let Some(obj) = v.as_object() else {
            return Err("行が JSON オブジェクトでない".into());
        };
        let state = match obj.get("state") {
            None | Some(serde_json::Value::Null) => return Ok(Self::Other(v)),
            Some(serde_json::Value::String(s)) => s.as_str(),
            Some(_) => return Err("state が文字列でない".into()),
        };
        let req_str = |k: &str| -> Result<String, String> {
            obj.get(k)
                .and_then(|x| x.as_str())
                .map(String::from)
                .ok_or_else(|| format!("{k} が無い"))
        };
        let run = req_str("run")?;
        let at = req_str("at")?;
        match state {
            "started" => {
                let kind = req_str("kind")?;
                let of = match obj.get("of") {
                    None | Some(serde_json::Value::Null) => None,
                    Some(serde_json::Value::String(s)) => Some(s.clone()),
                    Some(_) => return Err("of が文字列でない".into()),
                };
                Ok(Self::Started { run, kind, at, of })
            }
            "staged" => {
                let arr = obj
                    .get("changes")
                    .and_then(|x| x.as_array())
                    .ok_or_else(|| "changes が無い".to_string())?;
                let mut changes = Vec::with_capacity(arr.len());
                for item in arr {
                    let Some(co) = item.as_object() else {
                        return Err("changes の要素がオブジェクトでない".into());
                    };
                    let target = co
                        .get("target")
                        .and_then(|x| x.as_str())
                        .ok_or_else(|| "target が無い".to_string())?
                        .to_string();
                    let before = parse_opt_str(co.get("before"), "before")?;
                    let after = parse_opt_str(co.get("after"), "after")?;
                    changes.push(Change {
                        target,
                        before,
                        after,
                    });
                }
                Ok(Self::Staged { run, at, changes })
            }
            "applied" => {
                let mut counts = BTreeMap::new();
                if let Some(co) = obj.get("counts").and_then(|x| x.as_object()) {
                    for (k, val) in co {
                        if let Some(n) = val.as_u64() {
                            counts.insert(k.clone(), n);
                        }
                    }
                }
                Ok(Self::Applied { run, at, counts })
            }
            "rolled_back" => {
                let mut kept = Vec::new();
                if let Some(arr) = obj.get("kept").and_then(|x| x.as_array()) {
                    for item in arr {
                        let Some(ko) = item.as_object() else {
                            return Err("kept の要素がオブジェクトでない".into());
                        };
                        let target = ko
                            .get("target")
                            .and_then(|x| x.as_str())
                            .ok_or_else(|| "kept.target が無い".to_string())?
                            .to_string();
                        let sha = ko
                            .get("sha")
                            .and_then(|x| x.as_str())
                            .ok_or_else(|| "kept.sha が無い".to_string())?
                            .to_string();
                        kept.push(Kept { target, sha });
                    }
                }
                Ok(Self::RolledBack { run, at, kept })
            }
            "aborted" => Ok(Self::Aborted { run, at }),
            other => Err(format!("未知の state: {other}")),
        }
    }

    pub fn run_id(&self) -> Option<&str> {
        match self {
            Self::Started { run, .. }
            | Self::Staged { run, .. }
            | Self::Applied { run, .. }
            | Self::RolledBack { run, .. }
            | Self::Aborted { run, .. } => Some(run),
            Self::Other(_) => None,
        }
    }

    pub fn state(&self) -> Option<RunState> {
        match self {
            Self::Started { .. } => Some(RunState::Started),
            Self::Staged { .. } => Some(RunState::Staged),
            Self::Applied { .. } => Some(RunState::Applied),
            Self::RolledBack { .. } => Some(RunState::RolledBack),
            Self::Aborted { .. } => Some(RunState::Aborted),
            Self::Other(_) => None,
        }
    }
}

fn parse_opt_str(v: Option<&serde_json::Value>, field: &str) -> Result<Option<String>, String> {
    match v {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{field} が文字列でない")),
    }
}

/// `pins.json` の 1 件（日次の要約 `summary:YYYY-MM-DD` だけ）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinEntry {
    pub run: String,
    pub at: String,
}

/// `DIR/versions/pins.json` の中身（同じ対象は後の戻しの `run` で上書き）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pins {
    pub pins: BTreeMap<String, PinEntry>,
}

impl Pins {
    pub fn to_json(&self) -> String {
        let mut map = serde_json::Map::new();
        for (target, entry) in &self.pins {
            map.insert(
                target.clone(),
                serde_json::json!({"run": entry.run, "at": entry.at}),
            );
        }
        serde_json::json!({"pins": map}).to_string()
    }

    pub fn from_json(s: &str) -> Result<Self, String> {
        let v: serde_json::Value =
            serde_json::from_str(s).map_err(|e| format!("pins.json が壊れている: {e}"))?;
        let obj = v
            .as_object()
            .and_then(|o| o.get("pins"))
            .and_then(|p| p.as_object())
            .ok_or_else(|| "pins.json の形が不正".to_string())?;
        let mut pins = BTreeMap::new();
        for (target, val) in obj {
            let Some(eo) = val.as_object() else {
                return Err("pins.json の要素が不正".into());
            };
            let run = eo
                .get("run")
                .and_then(|x| x.as_str())
                .ok_or_else(|| "pins.json に run が無い".to_string())?
                .to_string();
            let at = eo
                .get("at")
                .and_then(|x| x.as_str())
                .ok_or_else(|| "pins.json に at が無い".to_string())?
                .to_string();
            pins.insert(target.clone(), PinEntry { run, at });
        }
        Ok(Self { pins })
    }
}

/// `versions/archive/<run>.jsonl` の 1 行（切り落とした項目）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveItem {
    pub text: String,
    pub date: String,
    pub dropped_at: String,
    pub run: String,
    pub list: String,
}

impl ArchiveItem {
    pub fn to_json_line(&self) -> String {
        serde_json::json!({
            "text": self.text,
            "date": self.date,
            "dropped_at": self.dropped_at,
            "run": self.run,
            "list": self.list,
        })
        .to_string()
    }

    pub fn from_json_line(line: &str) -> Result<Self, String> {
        let v: serde_json::Value =
            serde_json::from_str(line).map_err(|e| format!("archive の行が壊れている: {e}"))?;
        let Some(o) = v.as_object() else {
            return Err("archive の行がオブジェクトでない".into());
        };
        let get = |k: &str| -> Result<String, String> {
            o.get(k)
                .and_then(|x| x.as_str())
                .map(String::from)
                .ok_or_else(|| format!("archive の行に {k} が無い"))
        };
        Ok(Self {
            text: get("text")?,
            date: get("date")?,
            dropped_at: get("dropped_at")?,
            run: get("run")?,
            list: get("list")?,
        })
    }
}

/// UNIX 秒と時差から RFC 3339 形式の時刻文字列を作る
pub fn format_at(unix_s: i64, offset_s: i64) -> String {
    let local = unix_s + offset_s;
    let days = local.div_euclid(86_400);
    let sec = local.rem_euclid(86_400);
    let (y, m, d) = civil(days);
    let hh = sec / 3600;
    let mm = (sec % 3600) / 60;
    let ss = sec % 60;
    let sign = if offset_s < 0 { '-' } else { '+' };
    let abs = offset_s.abs();
    let oh = abs / 3600;
    let om = (abs % 3600) / 60;
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}{sign}{oh:02}:{om:02}")
}

/// `runs.jsonl` を読む。ファイルが無ければ空。改行の無い末尾と UTF-8・JSON として壊れた最後の 1 行は捨て、形が未知の行は Err にする
pub fn read_runs(path: &Path) -> Result<Vec<RunLine>, String> {
    let (lines, _) = read_runs_with_valid_len(path)?;
    Ok(lines)
}

/// `(読めた行, 有効な終端のバイト長)` を返す。末尾に改行の無い書きかけや UTF-8・JSON として壊れた最後の 1 行があれば `valid_len < file_len`
fn read_runs_with_valid_len(path: &Path) -> Result<(Vec<RunLine>, usize), String> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(e) => return Err(format!("runs.jsonl を読めない: {e}")),
    };
    parse_runs_bytes(&bytes)
}

fn parse_runs_bytes(bytes: &[u8]) -> Result<(Vec<RunLine>, usize), String> {
    let mut terminated: Vec<(usize, &[u8])> = Vec::new();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            terminated.push((i + 1, &bytes[start..i]));
            start = i + 1;
        }
    }
    let has_unterminated = start < bytes.len();
    let mut out = Vec::new();
    let mut valid_len = 0usize;
    let total = terminated.len();
    for (idx, (end_pos, raw)) in terminated.into_iter().enumerate() {
        let trimmed = raw.strip_suffix(b"\r").unwrap_or(raw);
        if trimmed.iter().all(u8::is_ascii_whitespace) {
            valid_len = end_pos;
            continue;
        }
        let value = match std::str::from_utf8(trimmed)
            .map_err(|e| format!("UTF-8 でない: {e}"))
            .and_then(|s| {
                serde_json::from_str::<serde_json::Value>(s).map_err(|e| format!("JSON 不正: {e}"))
            }) {
            Ok(v) => v,
            Err(e) => {
                if !has_unterminated && idx + 1 == total {
                    // 壊れた最後の 1 行は捨てる（UTF-8・JSON として読めないものに限る）
                    break;
                }
                return Err(format!("runs.jsonl の {} 行目が壊れている（{e}）", idx + 1));
            }
        };
        match RunLine::from_value(value) {
            Ok(line) => {
                out.push(line);
                valid_len = end_pos;
            }
            Err(e) => {
                return Err(format!("runs.jsonl の {} 行目の形が未知（{e}）", idx + 1));
            }
        }
    }
    Ok((out, valid_len))
}

// ---------- 対象の解決 ----------

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedTarget {
    Path(PathBuf),
    NeedVault,
    Invalid(String),
}

fn is_safe_rel_path(rel: &str) -> bool {
    if rel.is_empty() {
        return false;
    }
    let mut has_normal = false;
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(_) => has_normal = true,
            _ => return false,
        }
    }
    has_normal
}

fn is_safe_run_id(run: &str) -> bool {
    !run.is_empty()
        && !run.starts_with('.')
        && !run.contains('/')
        && !run.contains('\\')
        && !run.contains("..")
}

// ---------- ロック・版の層本体 ----------

/// 版の層の排他ロック（`DIR/versions/.lock`）。保持する間は排他を保ち、Drop で手放す（ファイル自体は残す）
#[derive(Debug)]
pub struct VersionsLock {
    file: fs::File,
}

impl Drop for VersionsLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// 起動時の後始末（回復）の結果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoverOutcome {
    /// 回復を終えた
    Done,
    /// `vault:*` を持つ `staged` の回があるのに保管庫の場所が無く、この起動では回復できない
    MissingVault,
}

/// 版の置き場（`DIR/versions/`）の操作
#[derive(Debug, Clone)]
pub struct Versions {
    /// 記憶の置き場（`DIR`）
    dir: PathBuf,
}

impl Versions {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    /// 試験用の差し込み口（`fail_after` と同じ）
    pub fn fail_after(n: usize) {
        fail_after(n);
    }

    pub fn root(&self) -> PathBuf {
        self.dir.join("versions")
    }

    pub fn runs_path(&self) -> PathBuf {
        self.root().join("runs.jsonl")
    }

    pub fn pins_path(&self) -> PathBuf {
        self.root().join("pins.json")
    }

    pub fn objects_dir(&self) -> PathBuf {
        self.root().join("objects")
    }

    pub fn archive_dir(&self) -> PathBuf {
        self.root().join("archive")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.root().join(".lock")
    }

    pub fn object_path(&self, sha: &str) -> Option<PathBuf> {
        is_valid_sha256(sha).then(|| self.objects_dir().join(&sha[..2]).join(sha))
    }

    /// `DIR/versions/` を 0700 で作る（既にあれば何もしない）
    pub fn ensure_dir(&self) -> Result<(), String> {
        make_private_dir(&self.root()).map_err(|e| format!("版の置き場を作れない: {e}"))
    }

    /// `versions/` と `index/` の下を全部たどり、フォルダ 0700・ファイル 0600 より緩くないか見る。
    /// `versions/` が無ければ何も作らずに通す
    pub fn check(dir: &Path) -> Result<(), String> {
        let versions_dir = dir.join("versions");
        match fs::symlink_metadata(&versions_dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("versions を読めない: {e}")),
            Ok(m) if !m.file_type().is_dir() => {
                return Err("versions がフォルダでない".into());
            }
            Ok(_) => {}
        }
        check_tree(dir, &versions_dir)?;
        let index_dir = dir.join("index");
        match fs::symlink_metadata(&index_dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("index を読めない: {e}")),
            Ok(m) if !m.file_type().is_dir() => {
                return Err("index がフォルダでない".into());
            }
            Ok(_) => check_tree(dir, &index_dir)?,
        }
        Ok(())
    }

    /// `DIR/versions/.lock` の排他ロックを待たずに取る（0600、中身は切り詰めない・書き換えない）。
    /// 取れなければ `Ok(None)`、取れれば `Ok(Some(lock))`。
    pub fn try_lock(&self) -> Result<Option<VersionsLock>, String> {
        let path = self.lock_path();
        let mut o = fs::OpenOptions::new();
        o.create(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let file = o
            .open(&path)
            .map_err(|e| format!("ロックファイルを開けない: {e}"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(VersionsLock { file })),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(e)) => Err(format!("ロックを取れない: {e}")),
        }
    }

    /// 中身を `objects/<頭2字>/<sha256>` に置く（同じ中身は 1 つだけ。既にあれば中身を確かめて書き直さない）
    pub fn put_object(&self, body: &[u8]) -> Result<String, String> {
        let sha = sha256_hex(body);
        let path = self.objects_dir().join(&sha[..2]).join(&sha);
        match fs::read(&path) {
            Ok(existing) => {
                if existing == body {
                    return Ok(sha);
                }
                return Err(format!("版の中身が壊れている（{sha}）"));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("版を読めない: {e}")),
        }
        write_verified(&path, body, None).map_err(|e| e.to_string())?;
        Ok(sha)
    }

    /// 版の中身を読む。無ければ `Ok(None)`、sha256 が合わなければ `Err`
    pub fn read_object(&self, sha: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(path) = self.object_path(sha) else {
            return Err("版の印が不正".into());
        };
        match fs::read(&path) {
            Ok(bytes) => {
                if sha256_hex(&bytes) != sha {
                    return Err(format!("版の中身が壊れている（{sha}）"));
                }
                Ok(Some(bytes))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("版を読めない: {e}")),
        }
    }

    /// `pins.json` を読む。無ければ `Ok(None)`
    pub fn read_pins(&self) -> Result<Option<Pins>, String> {
        match fs::read_to_string(self.pins_path()) {
            Ok(s) => Pins::from_json(&s).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("pins.json を読めない: {e}")),
        }
    }

    /// 対象文字列（`vault:...` / `summary:...` / `archive:...` / `pins`）をファイルパスに解決する
    pub fn target_path(&self, target: &str, vault_root: Option<&Path>) -> Result<PathBuf, String> {
        match self.resolve_target(target, vault_root) {
            ResolvedTarget::Path(p) => Ok(p),
            ResolvedTarget::NeedVault => Err("保管庫の場所が無い".into()),
            ResolvedTarget::Invalid(e) => Err(e),
        }
    }

    fn resolve_target(&self, target: &str, vault_root: Option<&Path>) -> ResolvedTarget {
        if target == "pins" {
            return ResolvedTarget::Path(self.pins_path());
        }
        if let Some(rel) = target.strip_prefix("vault:") {
            if !is_safe_rel_path(rel) {
                return ResolvedTarget::Invalid(format!("保管庫の対象名が不正: {target}"));
            }
            return match vault_root {
                Some(root) => ResolvedTarget::Path(root.join(rel)),
                None => ResolvedTarget::NeedVault,
            };
        }
        if let Some(id) = target.strip_prefix("summary:") {
            if day_number(id).is_some() {
                return ResolvedTarget::Path(self.dir.join("summary").join(format!("{id}.json")));
            }
            if parse_week(id).is_some() {
                return ResolvedTarget::Path(
                    self.dir
                        .join("summary")
                        .join("week")
                        .join(format!("{id}.json")),
                );
            }
            if parse_month(id).is_some() {
                return ResolvedTarget::Path(
                    self.dir
                        .join("summary")
                        .join("month")
                        .join(format!("{id}.json")),
                );
            }
            return ResolvedTarget::Invalid(format!("要約の対象名が不正: {target}"));
        }
        // 設計 r18 B-3 の forget モデルは週・月を week:<id>・month:<id> とも書く。
        // summary:<id> でも同じファイルを指す（既存の書き方を残す）。
        if let Some(id) = target.strip_prefix("week:") {
            if parse_week(id).is_some() {
                return ResolvedTarget::Path(
                    self.dir
                        .join("summary")
                        .join("week")
                        .join(format!("{id}.json")),
                );
            }
            return ResolvedTarget::Invalid(format!("週の対象名が不正: {target}"));
        }
        if let Some(id) = target.strip_prefix("month:") {
            if parse_month(id).is_some() {
                return ResolvedTarget::Path(
                    self.dir
                        .join("summary")
                        .join("month")
                        .join(format!("{id}.json")),
                );
            }
            return ResolvedTarget::Invalid(format!("月の対象名が不正: {target}"));
        }
        if let Some(run) = target.strip_prefix("archive:") {
            if !is_safe_run_id(run) {
                return ResolvedTarget::Invalid(format!("archive の対象名が不正: {target}"));
            }
            return ResolvedTarget::Path(self.archive_dir().join(format!("{run}.jsonl")));
        }
        ResolvedTarget::Invalid(format!("未知の対象: {target}"))
    }

    /// 起動時の後始末（手順 8 → forget の続きフック → 指されない objects の掃除 → 一時ファイルの掃除）。
    /// 呼び手は先に `try_lock` で版の層の排他ロックを取ってから呼ぶこと
    pub fn recover(
        &self,
        vault_root: Option<&Path>,
        now_unix: i64,
        offset_s: i64,
        notes: &mut Vec<String>,
    ) -> Result<RecoverOutcome, String> {
        let runs_path = self.runs_path();
        let (mut lines, valid_len) = read_runs_with_valid_len(&runs_path)?;
        let (order, records) = summarize_runs(&lines);

        // 先に `staged` の回に `vault:*` があるのに保管庫の場所が無い場合を確かめる（何も書かずに返す）
        for run_id in &order {
            let Some(rec) = records.get(run_id) else {
                continue;
            };
            if rec.state == RunState::Staged
                && vault_root.is_none()
                && rec.changes.iter().any(|c| c.target.starts_with("vault:"))
            {
                return Ok(RecoverOutcome::MissingVault);
            }
        }

        // 改行の無い書きかけ・UTF-8/JSON として壊れた末尾の 1 行があれば、新しい行を足す前に有効な終端まで詰める
        if runs_path.exists() {
            let file_len = fs::metadata(&runs_path)
                .map_err(|e| format!("runs.jsonl の大きさを読めない: {e}"))?
                .len() as usize;
            if valid_len < file_len {
                truncate_file(&runs_path, valid_len as u64)?;
            }
        }

        let at = format_at(now_unix, offset_s);
        let mut vault_sweep_dirs: BTreeSet<PathBuf> = BTreeSet::new();

        // (a) 一番新しい state が staged の回
        for run_id in &order {
            let Some(rec) = records.get(run_id) else {
                continue;
            };
            if rec.state != RunState::Staged {
                continue;
            }
            for c in &rec.changes {
                if c.target.starts_with("vault:") {
                    if let ResolvedTarget::Path(p) = self.resolve_target(&c.target, vault_root) {
                        if let Some(parent) = p.parent() {
                            vault_sweep_dirs.insert(parent.to_path_buf());
                        }
                    }
                }
            }
            let appended = self.rollback_staged(run_id, &rec.changes, vault_root, &at, notes)?;
            lines.push(appended);
        }

        // (b) 一番新しい state が started の回
        for run_id in &order {
            let Some(rec) = records.get(run_id) else {
                continue;
            };
            if rec.state != RunState::Started {
                continue;
            }
            let aborted = RunLine::Aborted {
                run: run_id.clone(),
                at: at.clone(),
            };
            append_durable(&runs_path, &aborted.to_json_line())?;
            lines.push(aborted);
        }

        // (c) 続きを待つ forget の手順 3〜5（PR1d で実装するフック）
        self.continue_pending_forgets(&lines, notes)?;

        // (d) 指されない objects の掃除
        self.sweep_unreferenced_objects(&lines, notes)?;

        // (e) 残った一時ファイルの掃除
        self.sweep_temp_files(&vault_sweep_dirs);

        Ok(RecoverOutcome::Done)
    }

    /// `staged` の回を照合して戻す（手順 7 と手順 8 で共用）。
    /// 全対象が `after` と一致すれば `applied` を、そうでなければ後ろから照合して戻し `rolled_back` を追記して返す
    pub(super) fn rollback_staged(
        &self,
        run_id: &str,
        changes: &[Change],
        vault_root: Option<&Path>,
        at: &str,
        notes: &mut Vec<String>,
    ) -> Result<RunLine, String> {
        let mut paths = Vec::with_capacity(changes.len());
        let mut all_after = true;
        for c in changes {
            let p = self.target_path(&c.target, vault_root)?;
            let cur = read_current_file(&p)?;
            if !matches_expected(&cur, &c.after) {
                all_after = false;
            }
            paths.push(p);
        }

        let runs_path = self.runs_path();
        if all_after {
            let line = RunLine::Applied {
                run: run_id.to_string(),
                at: at.to_string(),
                counts: BTreeMap::new(),
            };
            append_durable(&runs_path, &line.to_json_line())?;
            return Ok(line);
        }

        // 手順 7 と同じ照合で後ろから戻す
        let mut kept: Vec<Kept> = Vec::new();
        for (c, p) in changes.iter().zip(paths.iter()).rev() {
            let cur = read_current_file(p)?;
            if matches_expected(&cur, &c.before) {
                continue;
            }
            if matches_expected(&cur, &c.after) {
                let expect = match &c.after {
                    Some(sha) => Some(Expect::Sha(sha.clone())),
                    None => Some(Expect::Absent),
                };
                match &c.before {
                    Some(before_sha) => match self.read_object(before_sha) {
                        Ok(Some(before_bytes)) => {
                            // 上書きする前に今の中身を版に取る（取れなければ上書きせずに止める）
                            if let CurrentFile::Present { bytes, .. } = &cur {
                                self.put_object(bytes)?;
                            }
                            match write_verified(p, &before_bytes, expect) {
                                Ok(()) => {}
                                Err(WriteError::Changed) => {
                                    self.keep_current_if_present(&c.target, p, &mut kept)?;
                                }
                                Err(WriteError::Io(e)) => return Err(e),
                            }
                        }
                        Ok(None) | Err(_) => {
                            if let CurrentFile::Present { bytes, .. } = cur {
                                let sha = self.put_object(&bytes)?;
                                kept.push(Kept {
                                    target: c.target.clone(),
                                    sha,
                                });
                            }
                            notes.push(format!(
                                "記憶（版）: 戻す前の版が見つからないため上書きしなかった（{}）",
                                c.target
                            ));
                        }
                    },
                    None => {
                        // 消す前に今の中身を版に取る（取れなければ消さずに止める）
                        if let CurrentFile::Present { bytes, .. } = &cur {
                            self.put_object(bytes)?;
                        }
                        match remove_verified(p, expect) {
                            Ok(()) => {}
                            Err(WriteError::Changed) => {
                                self.keep_current_if_present(&c.target, p, &mut kept)?;
                            }
                            Err(WriteError::Io(e)) => return Err(e),
                        }
                    }
                }
            } else if let CurrentFile::Present { bytes, .. } = cur {
                let sha = self.put_object(&bytes)?;
                kept.push(Kept {
                    target: c.target.clone(),
                    sha,
                });
            }
        }

        if !kept.is_empty() {
            notes.push(format!(
                "記憶（版）: 戻しの照合で上書きせず版に残した対象 {} 件",
                kept.len()
            ));
        }

        // kept の objects を先に書き終えてから rolled_back を足す
        let line = RunLine::RolledBack {
            run: run_id.to_string(),
            at: at.to_string(),
            kept,
        };
        append_durable(&runs_path, &line.to_json_line())?;
        Ok(line)
    }

    fn keep_current_if_present(
        &self,
        target: &str,
        path: &Path,
        kept: &mut Vec<Kept>,
    ) -> Result<(), String> {
        if let CurrentFile::Present { bytes, .. } = read_current_file(path)? {
            let sha = self.put_object(&bytes)?;
            kept.push(Kept {
                target: target.to_string(),
                sha,
            });
        }
        Ok(())
    }

    /// PR1d で続きを待つ forget の手順 3〜5 をここに入れる（PR1a では何もしない）
    fn continue_pending_forgets(
        &self,
        _lines: &[RunLine],
        _notes: &mut [String],
    ) -> Result<(), String> {
        Ok(())
    }

    fn sweep_unreferenced_objects(
        &self,
        lines: &[RunLine],
        notes: &mut Vec<String>,
    ) -> Result<(), String> {
        // 保守的な規則（PR1a）: state の無い行（将来の forget 行など）が 1 行でもあれば掃除を丸ごと見送る
        if lines.iter().any(|l| matches!(l, RunLine::Other(_))) {
            notes.push("記憶（版）: 未知の行があるため指されない版の掃除を見送った".into());
            return Ok(());
        }
        let objects_dir = self.objects_dir();
        if !objects_dir.is_dir() {
            return Ok(());
        }
        // runs.jsonl が無い・空なのに objects/ に中身があるときは、掃除を丸ごと見送る
        if lines.is_empty() && objects_has_files(&objects_dir)? {
            notes.push(
                "記憶（版）: runs.jsonl が無いのに版の objects があるため指されない版の掃除を見送った"
                    .into(),
            );
            return Ok(());
        }
        let mut referenced: BTreeSet<String> = BTreeSet::new();
        for line in lines {
            match line {
                RunLine::Staged { changes, .. } => {
                    for c in changes {
                        if let Some(s) = &c.before {
                            referenced.insert(s.clone());
                        }
                        if let Some(s) = &c.after {
                            referenced.insert(s.clone());
                        }
                    }
                }
                RunLine::RolledBack { kept, .. } => {
                    for k in kept {
                        referenced.insert(k.sha.clone());
                    }
                }
                RunLine::Started { .. }
                | RunLine::Applied { .. }
                | RunLine::Aborted { .. }
                | RunLine::Other(_) => {}
            }
        }
        let rd =
            fs::read_dir(&objects_dir).map_err(|e| format!("objects フォルダを読めない: {e}"))?;
        for entry in rd.flatten() {
            let sub = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(sub_rd) = fs::read_dir(&sub) else {
                continue;
            };
            let mut removed_any = false;
            for obj in sub_rd.flatten() {
                if !obj.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                let name = obj.file_name().to_string_lossy().into_owned();
                if is_dc_temp_name(&name) {
                    continue;
                }
                if is_valid_sha256(&name)
                    && !referenced.contains(&name)
                    && fs::remove_file(obj.path()).is_ok()
                {
                    removed_any = true;
                }
            }
            if removed_any {
                let _ = sync_dir(&sub);
            }
        }
        Ok(())
    }

    fn sweep_temp_files(&self, vault_dirs: &BTreeSet<PathBuf>) {
        sweep_temp_recursive(&self.root());
        sweep_temp_recursive(&self.dir.join("summary"));
        for dir in vault_dirs {
            sweep_temp_flat(dir);
        }
    }
}

// ---------- 内部ヘルパ ----------

struct RunRecord {
    state: RunState,
    changes: Vec<Change>,
}

fn summarize_runs(lines: &[RunLine]) -> (Vec<String>, BTreeMap<String, RunRecord>) {
    let mut order = Vec::new();
    let mut map: BTreeMap<String, RunRecord> = BTreeMap::new();
    for line in lines {
        let (Some(run_id), Some(state)) = (line.run_id(), line.state()) else {
            continue;
        };
        if !map.contains_key(run_id) {
            order.push(run_id.to_string());
        }
        let rec = map.entry(run_id.to_string()).or_insert_with(|| RunRecord {
            state,
            changes: Vec::new(),
        });
        rec.state = state;
        if let RunLine::Staged { changes, .. } = line {
            rec.changes = changes.clone();
        }
    }
    (order, map)
}

enum CurrentFile {
    Absent,
    Present { bytes: Vec<u8>, sha: String },
}

fn read_current_file(path: &Path) -> Result<CurrentFile, String> {
    match fs::read(path) {
        Ok(bytes) => {
            let sha = sha256_hex(&bytes);
            Ok(CurrentFile::Present { bytes, sha })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(CurrentFile::Absent),
        Err(e) => Err(format!("対象を読めない: {e}")),
    }
}

fn matches_expected(cur: &CurrentFile, expected: &Option<String>) -> bool {
    match (cur, expected) {
        (CurrentFile::Absent, None) => true,
        (CurrentFile::Present { sha, .. }, Some(want)) => sha == want,
        _ => false,
    }
}

fn objects_has_files(objects_dir: &Path) -> Result<bool, String> {
    let rd = fs::read_dir(objects_dir).map_err(|e| format!("objects フォルダを読めない: {e}"))?;
    for entry in rd.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(sub_rd) = fs::read_dir(entry.path()) else {
            continue;
        };
        for obj in sub_rd.flatten() {
            if obj.file_type().is_ok_and(|t| t.is_file()) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn truncate_file(path: &Path, len: u64) -> Result<(), String> {
    let f = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|e| format!("runs.jsonl を開けない: {e}"))?;
    f.set_len(len)
        .map_err(|e| format!("runs.jsonl を整えられない: {e}"))?;
    f.sync_all()
        .map_err(|e| format!("runs.jsonl を同期できない: {e}"))?;
    Ok(())
}

fn check_tree(base: &Path, dir: &Path) -> Result<(), String> {
    let rel_dir = dir.strip_prefix(base).unwrap_or(dir);
    match mode_of(dir) {
        Some(m) if m & 0o077 == 0 => {}
        Some(m) => {
            return Err(format!(
                "フォルダの権限が緩い（{}: {m:o}。0700 にしてください）",
                rel_dir.display()
            ));
        }
        None => {
            return Err(format!("フォルダを読めない（{}）", rel_dir.display()));
        }
    }
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| format!("フォルダを読めない（{}: {e}）", rel_dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("フォルダを読めない（{}: {e}）", rel_dir.display()))?;
    entries.sort_by_key(fs::DirEntry::file_name);

    for entry in entries {
        let p = entry.path();
        let rel = p.strip_prefix(base).unwrap_or(&p);
        let ft = entry
            .file_type()
            .map_err(|e| format!("種類を読めない（{}: {e}）", rel.display()))?;
        if ft.is_symlink() {
            return Err(format!("想定外のリンクがある（{}）", rel.display()));
        }
        if ft.is_dir() {
            check_tree(base, &p)?;
        } else if ft.is_file() {
            match mode_of(&p) {
                Some(m) if m & 0o077 == 0 => {}
                Some(m) => {
                    return Err(format!(
                        "ファイルの権限が緩い（{}: {m:o}。0600 にしてください）",
                        rel.display()
                    ));
                }
                None => return Err(format!("ファイルを読めない（{}）", rel.display())),
            }
        }
    }
    Ok(())
}

fn sweep_temp_recursive(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut removed = false;
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        if ft.is_dir() {
            sweep_temp_recursive(&p);
        } else if ft.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_dc_temp_name(&name) && fs::remove_file(&p).is_ok() {
                removed = true;
            }
        }
    }
    if removed {
        let _ = sync_dir(dir);
    }
}

fn sweep_temp_flat(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut removed = false;
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_dc_temp_name(&name) && fs::remove_file(entry.path()).is_ok() {
                removed = true;
            }
        }
    }
    if removed {
        let _ = sync_dir(dir);
    }
}

#[cfg(test)]
#[path = "versions_tests.rs"]
mod tests;
