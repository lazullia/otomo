//! r36: HA の長期アクセストークンの読み込み。値は記録・エラーに出さない（`Token` の Debug も伏せる）。
//!
//! 順番: 環境変数 `HA_TOKEN` → 設定の `token_file`（リポジトリの外のファイル。権限が 0600 より広ければ警告）。
use std::fmt;

#[derive(Clone, PartialEq)]
pub struct Token(String);

impl Token {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Token(伏せた・{} 字)", self.0.chars().count())
    }
}

/// 読んだトークンと、警告（あれば）。
pub fn load(env: Option<String>, file: Option<&str>) -> Result<(Token, Vec<String>), String> {
    let mut warn = Vec::new();
    if let Some(t) = env.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        return Ok((Token(t), warn));
    }
    let Some(p) = file else {
        return Err("トークンが無い（環境変数 HA_TOKEN か、設定の token_file）".into());
    };
    let meta =
        std::fs::metadata(p).map_err(|e| format!("token_file を読めない（{}）", e.kind()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            warn.push(format!(
                "token_file の権限が {mode:o}（ほかの人も読める）。chmod 600 にしてください"
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    let s =
        std::fs::read_to_string(p).map_err(|e| format!("token_file を読めない（{}）", e.kind()))?;
    let t = s.trim().to_string();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return Err("token_file の中身がトークン 1 つの形でない".into());
    }
    Ok((Token(t), warn))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMMY: &str = "dummy-token-for-tests-0000";

    #[test]
    fn env_first_and_never_printed() {
        let (t, w) = load(Some(DUMMY.into()), Some("/nonexistent")).unwrap();
        assert_eq!(t.expose(), DUMMY);
        assert!(w.is_empty());
        assert!(!format!("{t:?}").contains(DUMMY));
    }

    #[cfg(unix)]
    #[test]
    fn file_with_wide_permissions_warns() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("ha-token-test-{}", std::process::id()));
        std::fs::write(&d, format!("{DUMMY}\n")).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o644)).unwrap();
        let (t, w) = load(None, d.to_str()).unwrap();
        assert_eq!(t.expose(), DUMMY);
        assert_eq!(w.len(), 1);
        assert!(!w[0].contains(DUMMY));
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(load(None, d.to_str()).unwrap().1.is_empty());
        std::fs::remove_file(&d).unwrap();
        let e = load(None, d.to_str()).unwrap_err();
        assert!(!e.contains(DUMMY));
        assert!(load(None, None).is_err());
        assert!(load(Some("  ".into()), None).is_err());
    }
}
