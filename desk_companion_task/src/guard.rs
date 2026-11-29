//! Gemini ワーカー（PR-2）: agy の設定ファイルと state_dir の確かめ（既定オフ）。
//! 確かめられないときはすべて通さない（fail closed）。記録・エラーの文に規則の中身・パス・設定の値は書かない。
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// オーナーの決め事（Q1〜Q9。すべて案 a）
pub const OWNER_DECISIONS: &[(&str, &str)] = &[
    ("Q1", "a"),
    ("Q2", "a"),
    ("Q3", "a"),
    ("Q4", "a"),
    ("Q5", "a"),
    ("Q6", "a"),
    ("Q7", "a"),
    ("Q8", "a"),
    ("Q9", "a"),
];

pub fn owner_decision(q: &str) -> Option<&'static str> {
    OWNER_DECISIONS
        .iter()
        .find(|(k, _)| *k == q)
        .map(|(_, v)| *v)
}

/// 課金の確かめで止めた印（`state_dir/credits.stop`）。ワーカーは消さない（オーナーが消す）
pub const CREDITS_STOP: &str = "credits.stop";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Credits(String),
    Permissions(String),
    ModeUnset,
    State(String),
    SandboxUnverified(String),
    /// 設定の組み合わせの誤り（B11。鍵の名前だけ）
    Config(String),
}

impl Refusal {
    pub fn reason(&self) -> &'static str {
        match self {
            Refusal::Credits(_) => "credits",
            Refusal::Permissions(_) => "permissions",
            Refusal::ModeUnset => "mode_unset",
            Refusal::State(_) => "state",
            Refusal::SandboxUnverified(_) => "sandbox_unverified",
            Refusal::Config(_) => "config",
        }
    }

    /// 記録に載せる短い説明（鍵の名前と件数まで。規則の中身・パス・値は含まない）
    pub fn detail(&self) -> &str {
        match self {
            Refusal::Credits(s)
            | Refusal::Permissions(s)
            | Refusal::State(s)
            | Refusal::SandboxUnverified(s)
            | Refusal::Config(s) => s,
            Refusal::ModeUnset => "agy.mode が未設定",
        }
    }
}

/// FIPS 180-4 SHA-256（小文字 16 進 64 字）。規則の要約にだけ使う（新しい crate を増やさない）
pub fn sha256_hex(data: &[u8]) -> String {
    const H0: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state = H0;
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity((data.len() + 9 + 63) & !63);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (dst, chunk) in w[..16].iter_mut().zip(block.chunks_exact(4)) {
            *dst = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for (&wi, &ki) in w.iter().zip(K.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(ki)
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
        for (s, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(add);
        }
    }
    let mut out = String::with_capacity(64);
    for word in state {
        use std::fmt::Write;
        let _ = write!(out, "{word:08x}");
    }
    out
}

fn sha256_rules(rules: &[&str]) -> String {
    let mut buf = Vec::new();
    for r in rules {
        buf.extend_from_slice(&(r.len() as u64).to_be_bytes());
        buf.extend_from_slice(r.as_bytes());
    }
    sha256_hex(&buf)
}

/// B15.4 の鍵の要約（`sandbox-ok` に書く形。規則の中身は含めず、件数と SHA-256 だけを持つ）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsSummary {
    pub tool_permission: Option<String>,
    pub agent_mode: Option<String>,
    pub allow_non_workspace_access: Option<bool>,
    pub allow_count: usize,
    pub allow_sha256: String,
    pub ask_count: usize,
    pub ask_sha256: String,
    pub deny_count: usize,
    pub deny_sha256: String,
}

impl SettingsSummary {
    pub fn to_json_value(&self) -> Value {
        serde_json::json!({
            "toolPermission": self.tool_permission,
            "agentMode": self.agent_mode,
            "allowNonWorkspaceAccess": self.allow_non_workspace_access,
            "permissions": {
                "allow_count": self.allow_count,
                "allow_sha256": self.allow_sha256,
                "ask_count": self.ask_count,
                "ask_sha256": self.ask_sha256,
                "deny_count": self.deny_count,
                "deny_sha256": self.deny_sha256,
            }
        })
    }

    pub fn from_json_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let tool_permission = match obj.get("toolPermission") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            _ => return None,
        };
        let agent_mode = match obj.get("agentMode") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            _ => return None,
        };
        let allow_non_workspace_access = match obj.get("allowNonWorkspaceAccess") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(b)) => Some(*b),
            _ => return None,
        };
        let perms = obj.get("permissions")?.as_object()?;
        let allow_count = perms.get("allow_count")?.as_u64()? as usize;
        let allow_sha256 = perms.get("allow_sha256")?.as_str()?.to_string();
        let ask_count = perms.get("ask_count")?.as_u64()? as usize;
        let ask_sha256 = perms.get("ask_sha256")?.as_str()?.to_string();
        let deny_count = perms.get("deny_count")?.as_u64()? as usize;
        let deny_sha256 = perms.get("deny_sha256")?.as_str()?.to_string();
        Some(Self {
            tool_permission,
            agent_mode,
            allow_non_workspace_access,
            allow_count,
            allow_sha256,
            ask_count,
            ask_sha256,
            deny_count,
            deny_sha256,
        })
    }
}

/// agy の設定ファイルの場所（`HOME/.gemini/antigravity-cli/settings.json`）
pub fn settings_path(home: Option<&Path>) -> Option<PathBuf> {
    home.filter(|h| !h.as_os_str().is_empty()).map(|h| {
        h.join(".gemini")
            .join("antigravity-cli")
            .join("settings.json")
    })
}

pub struct Policy<'a> {
    pub credits_check: bool,
    pub permissions_check: bool,
    /// 引数に `--mode m` を付けるときは `Some(m)`
    pub mode_flag: Option<&'a str>,
    pub allowed_rules: &'a [String],
    pub allowed_agent_modes: &'a [String],
    /// sandbox の試し実行のときだけ `true`（本番では `false` のため `proceed-in-sandbox` は `sandbox-ok` 無しでは通さない）
    pub probe: bool,
    /// 本番の札で `sandbox-ok` に記録された B15.4 要約（一致時のみ `proceed-in-sandbox` を許し、差分があれば `SandboxUnverified`）
    pub sandbox_ok_summary: Option<&'a SettingsSummary>,
}

fn check_string_array<'a>(
    perms: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<&'a str>>, Refusal> {
    match perms.get(key) {
        None => Ok(None),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str() else {
                    return Err(Refusal::Permissions(format!(
                        "permissions.{key} に文字列以外がある"
                    )));
                };
                out.push(s);
            }
            Ok(Some(out))
        }
        Some(_) => Err(Refusal::Permissions(format!(
            "permissions.{key} が配列ではない"
        ))),
    }
}

fn extract_b154_summary(
    obj: &serde_json::Map<String, Value>,
) -> Result<(SettingsSummary, Vec<&str>), Refusal> {
    let (allow, ask, deny) = if let Some(pv) = obj.get("permissions") {
        let Some(perms) = pv.as_object() else {
            return Err(Refusal::Permissions(
                "permissions がオブジェクトではない".into(),
            ));
        };
        let allow = check_string_array(perms, "allow")?.unwrap_or_default();
        let ask = check_string_array(perms, "ask")?.unwrap_or_default();
        let deny = check_string_array(perms, "deny")?.unwrap_or_default();
        (allow, ask, deny)
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    let tool_permission = match obj.get("toolPermission") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(Refusal::Permissions("toolPermission の型が違う".into())),
    };
    let allow_non_workspace_access = match obj.get("allowNonWorkspaceAccess") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => {
            return Err(Refusal::Permissions(
                "allowNonWorkspaceAccess の型が違う".into(),
            ))
        }
    };
    let agent_mode = match obj.get("agentMode") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(Refusal::Permissions("agentMode の型が違う".into())),
    };
    let summary = SettingsSummary {
        tool_permission,
        agent_mode,
        allow_non_workspace_access,
        allow_count: allow.len(),
        allow_sha256: sha256_rules(&allow),
        ask_count: ask.len(),
        ask_sha256: sha256_rules(&ask),
        deny_count: deny.len(),
        deny_sha256: sha256_rules(&deny),
    };
    Ok((summary, allow))
}

fn read_settings_json(path: Option<&Path>, credits_primary: bool) -> Result<Value, Refusal> {
    let file_err = |msg: &str| {
        if credits_primary {
            Refusal::Credits(msg.to_string())
        } else {
            Refusal::Permissions(msg.to_string())
        }
    };
    let path = path.ok_or_else(|| file_err("設定ファイルの場所が決まらない"))?;
    let meta =
        std::fs::symlink_metadata(path).map_err(|_| file_err("設定ファイルが見つからない"))?;
    if !meta.file_type().is_file() {
        return Err(file_err("設定ファイルが通常のファイルではない"));
    }
    let text = std::fs::read_to_string(path).map_err(|_| file_err("設定ファイルを読めない"))?;
    let v: Value =
        serde_json::from_str(&text).map_err(|_| file_err("設定ファイルの JSON を読めない"))?;
    if !v.is_object() {
        return Err(file_err("設定ファイルが JSON オブジェクトではない"));
    }
    Ok(v)
}

/// agy の設定ファイルから B15.4 の鍵の要約だけを取り出す（規則の中身は持たない）
pub fn summarize_settings(path: Option<&Path>) -> Result<SettingsSummary, Refusal> {
    let v = read_settings_json(path, false)?;
    let obj = v
        .as_object()
        .ok_or_else(|| Refusal::Permissions("設定ファイルが JSON オブジェクトではない".into()))?;
    extract_b154_summary(obj).map(|(s, _)| s)
}

/// agy の設定ファイルを確かめる。`credits_check` と `permissions_check` が両方オフならファイルに触れず Ok
pub fn check_settings(path: Option<&Path>, p: &Policy) -> Result<(), Refusal> {
    if !p.credits_check && !p.permissions_check {
        return Ok(());
    }
    let v = read_settings_json(path, p.credits_check)?;
    let obj = v.as_object().ok_or_else(|| {
        if p.credits_check {
            Refusal::Credits("設定ファイルが JSON オブジェクトではない".into())
        } else {
            Refusal::Permissions("設定ファイルが JSON オブジェクトではない".into())
        }
    })?;

    if p.credits_check {
        match obj.get("useG1Credits") {
            Some(Value::Bool(false)) => {}
            Some(Value::Bool(true)) => {
                return Err(Refusal::Credits("useG1Credits が false ではない".into()));
            }
            Some(_) => {
                return Err(Refusal::Credits("useG1Credits の型が違う".into()));
            }
            None => {
                return Err(Refusal::Credits("useG1Credits が無い".into()));
            }
        }
    }

    if p.permissions_check {
        let (summary, allow) = extract_b154_summary(obj)?;
        if let Some(want) = p.sandbox_ok_summary {
            if want != &summary {
                return Err(Refusal::SandboxUnverified(
                    "sandbox-ok の B15.4 要約と違う".into(),
                ));
            }
        }
        let bad = allow
            .iter()
            .filter(|r| !p.allowed_rules.iter().any(|a| a == *r))
            .count();
        if bad > 0 {
            return Err(Refusal::Permissions(format!(
                "permissions.allow に規則 {} 件、許可外 {} 件",
                allow.len(),
                bad
            )));
        }

        match summary.tool_permission.as_deref() {
            None | Some("request-review") | Some("strict") => {}
            Some("proceed-in-sandbox") if p.probe || p.sandbox_ok_summary.is_some() => {}
            Some(_) => {
                return Err(Refusal::Permissions("toolPermission が許可外".into()));
            }
        }

        if summary.allow_non_workspace_access == Some(true) {
            return Err(Refusal::Permissions(
                "allowNonWorkspaceAccess が有効".into(),
            ));
        }

        match (p.mode_flag, summary.agent_mode.as_deref()) {
            (Some(_), _) => {}
            (None, None) => {
                return Err(Refusal::Permissions("agentMode が無い".into()));
            }
            (None, Some(s)) => {
                if s.eq_ignore_ascii_case("auto") || !p.allowed_agent_modes.iter().any(|m| m == s) {
                    return Err(Refusal::Permissions("agentMode が許可外".into()));
                }
            }
        }
    }

    Ok(())
}

/// `state_dir` を確かめる（無ければ 0700 で作る。シンボリックリンクは不可、持ち主は自分、権限は 0700 に締めて確かめる）
pub fn check_state_dir(dir: &Path) -> Result<(), Refusal> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut b = std::fs::DirBuilder::new();
            b.recursive(true).mode(0o700);
            b.create(dir)
                .map_err(|_| Refusal::State("state_dir を作れない".into()))?;
        }
        Err(_) => {
            return Err(Refusal::State("state_dir を確かめられない".into()));
        }
        Ok(_) => {}
    }
    let meta = std::fs::symlink_metadata(dir)
        .map_err(|_| Refusal::State("state_dir を確かめられない".into()))?;
    if !meta.file_type().is_dir() {
        return Err(Refusal::State(
            "state_dir が通常のディレクトリではない".into(),
        ));
    }
    // SAFETY: geteuid は副作用のないシステムコール
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid {
        return Err(Refusal::State("state_dir の持ち主が違う".into()));
    }
    if meta.mode() & 0o7777 != 0o700 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Refusal::State("state_dir の権限を 0700 にできない".into()))?;
    }
    let meta2 = std::fs::symlink_metadata(dir)
        .map_err(|_| Refusal::State("state_dir を確かめられない".into()))?;
    if !meta2.file_type().is_dir() || meta2.uid() != euid || (meta2.mode() & 0o7777) != 0o700 {
        return Err(Refusal::State("state_dir の権限が 0700 ではない".into()));
    }
    Ok(())
}

type Stamp = (u64, Option<SystemTime>, u64);

fn stat_stamp(path: Option<&Path>) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let p = path?;
    let m = std::fs::symlink_metadata(p).ok()?;
    if !m.file_type().is_file() {
        return None;
    }
    Some((m.len(), m.modified().ok(), m.ino()))
}

/// 実行中の agy の設定ファイルの見張り（大きさ・更新時刻・inode が変わるか消えたら確かめ直す）
pub struct Watch {
    path: Option<PathBuf>,
    stamp: Option<Stamp>,
}

impl Watch {
    pub fn new(path: Option<PathBuf>) -> Self {
        let stamp = stat_stamp(path.as_deref());
        Self { path, stamp }
    }

    pub fn changed_and_failed(&mut self, p: &Policy) -> Option<Refusal> {
        if !p.credits_check && !p.permissions_check {
            return None;
        }
        let cur = stat_stamp(self.path.as_deref());
        if cur.is_none() || cur != self.stamp {
            self.stamp = cur;
            return check_settings(self.path.as_deref(), p).err();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "dc-guard-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn write(&self, name: &str, body: &str) -> PathBuf {
            let p = self.0.join(name);
            std::fs::write(&p, body).unwrap();
            p
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn credits_policy() -> Policy<'static> {
        Policy {
            credits_check: true,
            permissions_check: false,
            mode_flag: None,
            allowed_rules: &[],
            allowed_agent_modes: &[],
            probe: false,
            sandbox_ok_summary: None,
        }
    }

    fn perms_policy<'a>(
        mode_flag: Option<&'a str>,
        allowed_rules: &'a [String],
        allowed_agent_modes: &'a [String],
        probe: bool,
    ) -> Policy<'a> {
        Policy {
            credits_check: false,
            permissions_check: true,
            mode_flag,
            allowed_rules,
            allowed_agent_modes,
            probe,
            sandbox_ok_summary: None,
        }
    }

    #[test]
    fn owner_decisions_q1_to_q9_are_a() {
        for q in ["Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7", "Q8", "Q9"] {
            assert_eq!(owner_decision(q), Some("a"), "{q}");
        }
        assert_eq!(owner_decision("Q10"), None);
    }

    #[test]
    fn settings_path_joins_under_home() {
        assert_eq!(
            settings_path(Some(Path::new("/Users/someone"))),
            Some(PathBuf::from(
                "/Users/someone/.gemini/antigravity-cli/settings.json"
            ))
        );
        assert_eq!(settings_path(None), None);
        assert_eq!(settings_path(Some(Path::new(""))), None);
    }

    #[test]
    fn both_checks_off_returns_ok_without_reading() {
        let p = Policy {
            credits_check: false,
            permissions_check: false,
            mode_flag: None,
            allowed_rules: &[],
            allowed_agent_modes: &[],
            probe: false,
            sandbox_ok_summary: None,
        };
        assert_eq!(check_settings(None, &p), Ok(()));
        assert_eq!(
            check_settings(Some(Path::new("/nonexistent/settings.json")), &p),
            Ok(())
        );
    }

    #[test]
    fn credits_check_fails_closed_on_everything_except_false() {
        let t = Tmp::new("credits");
        let pol = credits_policy();
        let ok = t.write("ok.json", r#"{"useG1Credits": false}"#);
        assert_eq!(check_settings(Some(&ok), &pol), Ok(()));

        for (name, body) in [
            ("true.json", r#"{"useG1Credits": true}"#),
            ("str_true.json", r#"{"useG1Credits": "true"}"#),
            ("str_false.json", r#"{"useG1Credits": "false"}"#),
            ("zero.json", r#"{"useG1Credits": 0}"#),
            ("null.json", r#"{"useG1Credits": null}"#),
            ("missing_key.json", r#"{}"#),
            ("broken.json", "{not json"),
            ("array.json", "[]"),
        ] {
            let p = t.write(name, body);
            let err = check_settings(Some(&p), &pol).unwrap_err();
            assert!(matches!(err, Refusal::Credits(_)), "{name}: {err:?}");
            assert_eq!(err.reason(), "credits");
        }
        // 無いファイル・None・シンボリックリンク・ディレクトリはすべて Credits で落とす
        assert!(matches!(
            check_settings(None, &pol),
            Err(Refusal::Credits(_))
        ));
        assert!(matches!(
            check_settings(Some(&t.0.join("missing.json")), &pol),
            Err(Refusal::Credits(_))
        ));
        let link = t.0.join("link.json");
        symlink(&ok, &link).unwrap();
        assert!(matches!(
            check_settings(Some(&link), &pol),
            Err(Refusal::Credits(_))
        ));
        let dir = t.0.join("adir");
        std::fs::create_dir(&dir).unwrap();
        assert!(matches!(
            check_settings(Some(&dir), &pol),
            Err(Refusal::Credits(_))
        ));
    }

    #[test]
    fn permissions_check_rules_and_no_content_leak() {
        let t = Tmp::new("perms");
        let rules = vec!["rule-a".to_string(), "rule-b".to_string()];
        let modes = vec!["plan".to_string()];

        // permissions.allow: 無い・空・すべて allowed_rules に含まれるなら通る
        let p_mode = perms_policy(Some("plan"), &rules, &modes, false);
        assert_eq!(
            check_settings(Some(&t.write("empty.json", r#"{}"#)), &p_mode),
            Ok(())
        );
        assert_eq!(
            check_settings(
                Some(&t.write(
                    "allow_ok.json",
                    r#"{"permissions":{"allow":["rule-a","rule-b"],"ask":["x"],"deny":["y"]}}"#
                )),
                &p_mode
            ),
            Ok(())
        );
        // 一部でも許可外なら落ち、規則の中身は出さない
        let err = check_settings(
            Some(&t.write(
                "allow_bad.json",
                r#"{"permissions":{"allow":["rule-a","SECRET_RULE_XYZ"]}}"#,
            )),
            &p_mode,
        )
        .unwrap_err();
        assert_eq!(err.reason(), "permissions");
        assert!(err.detail().contains("2 件") && err.detail().contains("1 件"));
        assert!(!err.detail().contains("SECRET_RULE_XYZ"));
        assert!(!err.detail().contains("rule-a"));

        // permissions の形・ask/deny の型違い
        for (n, b) in [
            ("p_arr.json", r#"{"permissions":[]}"#),
            ("allow_str.json", r#"{"permissions":{"allow":"rule-a"}}"#),
            ("allow_num.json", r#"{"permissions":{"allow":[1]}}"#),
            ("ask_bad.json", r#"{"permissions":{"ask":[1]}}"#),
            ("deny_bad.json", r#"{"permissions":{"deny":"x"}}"#),
        ] {
            assert!(
                matches!(
                    check_settings(Some(&t.write(n, b)), &p_mode),
                    Err(Refusal::Permissions(_))
                ),
                "{n}"
            );
        }

        // toolPermission
        for ok_tp in ["request-review", "strict"] {
            let p = t.write(
                &format!("tp_{ok_tp}.json"),
                &format!(r#"{{"toolPermission":"{ok_tp}"}}"#),
            );
            assert_eq!(check_settings(Some(&p), &p_mode), Ok(()));
        }
        let pis = t.write("tp_pis.json", r#"{"toolPermission":"proceed-in-sandbox"}"#);
        assert!(matches!(
            check_settings(Some(&pis), &p_mode),
            Err(Refusal::Permissions(_))
        ));
        let p_probe = perms_policy(Some("plan"), &rules, &modes, true);
        assert_eq!(check_settings(Some(&pis), &p_probe), Ok(()));
        for bad_tp in [
            r#"{"toolPermission":"always-proceed"}"#,
            r#"{"toolPermission":"unknown"}"#,
            r#"{"toolPermission":true}"#,
        ] {
            assert!(matches!(
                check_settings(Some(&t.write("tp_bad.json", bad_tp)), &p_probe),
                Err(Refusal::Permissions(_))
            ));
        }

        // allowNonWorkspaceAccess
        assert_eq!(
            check_settings(
                Some(&t.write("nwa_f.json", r#"{"allowNonWorkspaceAccess":false}"#)),
                &p_mode
            ),
            Ok(())
        );
        for bad in [
            r#"{"allowNonWorkspaceAccess":true}"#,
            r#"{"allowNonWorkspaceAccess":"false"}"#,
        ] {
            assert!(matches!(
                check_settings(Some(&t.write("nwa_bad.json", bad)), &p_mode),
                Err(Refusal::Permissions(_))
            ));
        }

        // agentMode: mode_flag あり（文字列か無しなら通る・非文字列は落ちる）
        assert_eq!(
            check_settings(
                Some(&t.write("am_auto.json", r#"{"agentMode":"auto"}"#)),
                &p_mode
            ),
            Ok(())
        );
        assert!(matches!(
            check_settings(Some(&t.write("am_num.json", r#"{"agentMode":1}"#)), &p_mode),
            Err(Refusal::Permissions(_))
        ));

        // agentMode: mode_flag なし（無し・非文字列・auto・許可外は落ちる）
        let p_nomode = perms_policy(None, &rules, &modes, false);
        assert_eq!(
            check_settings(
                Some(&t.write("am_plan.json", r#"{"agentMode":"plan"}"#)),
                &p_nomode
            ),
            Ok(())
        );
        for bad in [
            r#"{}"#,
            r#"{"agentMode":1}"#,
            r#"{"agentMode":"auto"}"#,
            r#"{"agentMode":"AUTO"}"#,
            r#"{"agentMode":"other"}"#,
        ] {
            assert!(
                matches!(
                    check_settings(Some(&t.write("am_bad.json", bad)), &p_nomode),
                    Err(Refusal::Permissions(_))
                ),
                "{bad}"
            );
        }
        // allowed_agent_modes が空なら常に落ちる
        let p_empty = perms_policy(None, &rules, &[], false);
        assert!(matches!(
            check_settings(
                Some(&t.write("am_plan2.json", r#"{"agentMode":"plan"}"#)),
                &p_empty
            ),
            Err(Refusal::Permissions(_))
        ));
    }

    #[test]
    fn watch_detects_rewrite_and_deletion() {
        let t = Tmp::new("watch");
        let p = t.write("settings.json", r#"{"useG1Credits": false}"#);
        let pol = credits_policy();
        let mut w = Watch::new(Some(p.clone()));
        assert_eq!(w.changed_and_failed(&pol), None);
        // true に書き換え（バイト数も変わる）
        std::fs::write(&p, r#"{"useG1Credits": true}"#).unwrap();
        assert!(matches!(
            w.changed_and_failed(&pol),
            Some(Refusal::Credits(_))
        ));
        // false に戻せば通る
        std::fs::write(&p, r#"{"useG1Credits": false}"#).unwrap();
        assert_eq!(w.changed_and_failed(&pol), None);
        // 消えたら落ちる
        std::fs::remove_file(&p).unwrap();
        assert!(matches!(
            w.changed_and_failed(&pol),
            Some(Refusal::Credits(_))
        ));
    }

    #[test]
    fn check_state_dir_creates_tightens_and_rejects_symlink() {
        let t = Tmp::new("state");
        let fresh = t.0.join("fresh");
        check_state_dir(&fresh).unwrap();
        let m = std::fs::symlink_metadata(&fresh)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777;
        assert_eq!(m, 0o700);

        let loose = t.0.join("loose");
        std::fs::create_dir(&loose).unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
        check_state_dir(&loose).unwrap();
        let m = std::fs::symlink_metadata(&loose)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777;
        assert_eq!(m, 0o700);

        let link = t.0.join("link");
        symlink(&fresh, &link).unwrap();
        assert!(matches!(check_state_dir(&link), Err(Refusal::State(_))));
    }

    #[test]
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn settings_summary_roundtrips_without_rule_bodies_and_gates_proceed_in_sandbox() {
        let t = Tmp::new("summary");
        let rules = vec!["SECRET_RULE_ALPHA".to_string()];
        let modes = vec!["synth_mode".to_string()];
        let p = t.write(
            "settings.json",
            r#"{
                "toolPermission": "proceed-in-sandbox",
                "agentMode": "synth_mode",
                "allowNonWorkspaceAccess": false,
                "permissions": {
                    "allow": ["SECRET_RULE_ALPHA"],
                    "ask": ["SECRET_ASK"],
                    "deny": ["SECRET_DENY"]
                }
            }"#,
        );
        let summary = summarize_settings(Some(&p)).unwrap();
        assert_eq!(
            summary.tool_permission.as_deref(),
            Some("proceed-in-sandbox")
        );
        assert_eq!(summary.agent_mode.as_deref(), Some("synth_mode"));
        assert_eq!(summary.allow_non_workspace_access, Some(false));
        assert_eq!(summary.allow_count, 1);
        assert_eq!(summary.ask_count, 1);
        assert_eq!(summary.deny_count, 1);
        let json = summary.to_json_value();
        let text = json.to_string();
        for secret in ["SECRET_RULE_ALPHA", "SECRET_ASK", "SECRET_DENY"] {
            assert!(!text.contains(secret), "{text}");
        }
        assert_eq!(
            SettingsSummary::from_json_value(&json),
            Some(summary.clone())
        );

        // sandbox_ok_summary 無しの本番 Policy では proceed-in-sandbox を拒否
        let prod_no_stamp = Policy {
            credits_check: false,
            permissions_check: true,
            mode_flag: Some("synth_mode"),
            allowed_rules: &rules,
            allowed_agent_modes: &modes,
            probe: false,
            sandbox_ok_summary: None,
        };
        assert!(matches!(
            check_settings(Some(&p), &prod_no_stamp),
            Err(Refusal::Permissions(_))
        ));

        // probe=true なら sandbox-ok 無しでも proceed-in-sandbox を許す
        let probe_pol = Policy {
            probe: true,
            ..prod_no_stamp
        };
        assert_eq!(check_settings(Some(&p), &probe_pol), Ok(()));

        // sandbox_ok_summary が一致していれば本番でも proceed-in-sandbox を許す
        let prod_verified = Policy {
            sandbox_ok_summary: Some(&summary),
            ..prod_no_stamp
        };
        assert_eq!(check_settings(Some(&p), &prod_verified), Ok(()));

        // 設定の規則が変わると SandboxUnverified で落ちる
        let p_changed = t.write(
            "settings_changed.json",
            r#"{
                "toolPermission": "proceed-in-sandbox",
                "agentMode": "synth_mode",
                "allowNonWorkspaceAccess": false,
                "permissions": {
                    "allow": [],
                    "ask": ["SECRET_ASK"],
                    "deny": ["SECRET_DENY"]
                }
            }"#,
        );
        let err = check_settings(Some(&p_changed), &prod_verified).unwrap_err();
        assert!(matches!(err, Refusal::SandboxUnverified(_)));
        assert_eq!(err.reason(), "sandbox_unverified");
    }
}
