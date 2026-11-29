//! Gemini ワーカー（PR-5 前半）: 保留の横ファイル（`{id}.hold`、0600）と枠待ちの状態（`state_dir/.runner-quota`、0600）。
//! どちらも理由・時刻・段の数だけを持ち、エラー本文・stderr・設定の値・パス・頼みの文は一切書かない。
use std::path::{Path, PathBuf};

/// 保留の横ファイルの拡張子（`{id}.hold`、0600）
pub const HOLD_EXT: &str = "hold";
/// 枠待ちの状態ファイル（`state_dir/.runner-quota`、0600）
pub const QUOTA_FILE: &str = ".runner-quota";
/// 横ファイル・状態ファイルの読み込み上限（バイト）
const MAX_META_BYTES: u64 = 4096;

/// `.hold` に書ける理由（B17 + 既存の `Refusal::State`）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldReason {
    Quota,
    Window,
    ModelWork,
    SandboxUnverified,
    Credits,
    ModeUnset,
    Permissions,
    ToolViolation,
    Config,
    State,
}

impl HoldReason {
    pub fn as_str(self) -> &'static str {
        match self {
            HoldReason::Quota => "quota",
            HoldReason::Window => "window",
            HoldReason::ModelWork => "model_work",
            HoldReason::SandboxUnverified => "sandbox_unverified",
            HoldReason::Credits => "credits",
            HoldReason::ModeUnset => "mode_unset",
            HoldReason::Permissions => "permissions",
            HoldReason::ToolViolation => "tool_violation",
            HoldReason::Config => "config",
            HoldReason::State => "state",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "quota" => Some(HoldReason::Quota),
            "window" => Some(HoldReason::Window),
            "model_work" => Some(HoldReason::ModelWork),
            "sandbox_unverified" => Some(HoldReason::SandboxUnverified),
            "credits" => Some(HoldReason::Credits),
            "mode_unset" => Some(HoldReason::ModeUnset),
            "permissions" => Some(HoldReason::Permissions),
            "tool_violation" => Some(HoldReason::ToolViolation),
            "config" => Some(HoldReason::Config),
            "state" => Some(HoldReason::State),
            _ => None,
        }
    }
}

/// `{id}.hold` の中身（理由と UNIX 秒だけ）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldMeta {
    pub reason: HoldReason,
    pub held_at: i64,
    pub resume_after: Option<i64>,
    pub created: i64,
}

impl HoldMeta {
    pub fn to_lines(&self) -> String {
        let mut out = format!(
            "reason={}\nheld_at={}\n",
            self.reason.as_str(),
            self.held_at
        );
        if let Some(ra) = self.resume_after {
            out.push_str(&format!("resume_after={ra}\n"));
        }
        out.push_str(&format!("created={}\n", self.created));
        out
    }

    /// 厳密に読む（知らない理由・知らない鍵・重複鍵・ゴミ行・必須欠けはすべて `None`）
    pub fn parse(text: &str) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        let mut reason: Option<HoldReason> = None;
        let mut held_at: Option<i64> = None;
        let mut resume_after: Option<i64> = None;
        let mut created: Option<i64> = None;
        for line in text.lines() {
            let (k, v) = line.split_once('=')?;
            match k {
                "reason" => {
                    if reason.is_some() {
                        return None;
                    }
                    reason = Some(HoldReason::parse(v)?);
                }
                "held_at" => {
                    if held_at.is_some() {
                        return None;
                    }
                    held_at = Some(v.parse::<i64>().ok()?);
                }
                "resume_after" => {
                    if resume_after.is_some() {
                        return None;
                    }
                    resume_after = Some(v.parse::<i64>().ok()?);
                }
                "created" => {
                    if created.is_some() {
                        return None;
                    }
                    created = Some(v.parse::<i64>().ok()?);
                }
                _ => return None,
            }
        }
        Some(Self {
            reason: reason?,
            held_at: held_at?,
            resume_after,
            created: created?,
        })
    }
}

/// `{id}.hold` を 0600 で書き出す
pub fn write_hold(queue_dir: &Path, id: &str, meta: &HoldMeta) -> std::io::Result<PathBuf> {
    crate::write_private_atomic(
        queue_dir,
        &format!("{id}.{HOLD_EXT}"),
        meta.to_lines().as_bytes(),
    )
}

/// `{id}.hold` を厳密に読む（無い・通常ファイルでない・読めない・壊れているなら `None`）
pub fn read_hold(queue_dir: &Path, id: &str) -> Option<HoldMeta> {
    let path = queue_dir.join(format!("{id}.{HOLD_EXT}"));
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_META_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    HoldMeta::parse(&text)
}

/// `{id}.hold` があれば消す
pub fn remove_hold(queue_dir: &Path, id: &str) {
    let _ = std::fs::remove_file(queue_dir.join(format!("{id}.{HOLD_EXT}")));
}

/// `state_dir/.runner-quota` の中身（入った時刻・再開時刻・段階だけ）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaState {
    pub entered: i64,
    pub resume_after: i64,
    pub level: usize,
}

impl QuotaState {
    pub fn to_lines(&self) -> String {
        format!(
            "entered={}\nresume_after={}\nlevel={}\n",
            self.entered, self.resume_after, self.level
        )
    }

    pub fn parse(text: &str) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        let mut entered: Option<i64> = None;
        let mut resume_after: Option<i64> = None;
        let mut level: Option<usize> = None;
        for line in text.lines() {
            let (k, v) = line.split_once('=')?;
            match k {
                "entered" => {
                    if entered.is_some() {
                        return None;
                    }
                    entered = Some(v.parse::<i64>().ok()?);
                }
                "resume_after" => {
                    if resume_after.is_some() {
                        return None;
                    }
                    resume_after = Some(v.parse::<i64>().ok()?);
                }
                "level" => {
                    if level.is_some() {
                        return None;
                    }
                    level = Some(v.parse::<usize>().ok()?);
                }
                _ => return None,
            }
        }
        Some(Self {
            entered: entered?,
            resume_after: resume_after?,
            level: level?,
        })
    }
}

/// `state_dir/.runner-quota` の読み結果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaFile {
    Absent,
    Valid(QuotaState),
    Unreadable,
}

/// `state_dir/.runner-quota` を読む（不在・正常・読めないを区別する）
pub fn read_quota_state(state_dir: &Path) -> QuotaFile {
    let path = state_dir.join(QUOTA_FILE);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                || e.raw_os_error() == Some(libc::ENOTDIR) =>
        {
            return QuotaFile::Absent;
        }
        Err(_) => return QuotaFile::Unreadable,
    };
    if !meta.file_type().is_file() || meta.len() > MAX_META_BYTES {
        return QuotaFile::Unreadable;
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return QuotaFile::Unreadable;
    };
    match QuotaState::parse(&text) {
        Some(q) => QuotaFile::Valid(q),
        None => QuotaFile::Unreadable,
    }
}

/// `state_dir/.runner-quota` を 0600 で書き出す
pub fn write_quota_state(state_dir: &Path, state: &QuotaState) -> std::io::Result<PathBuf> {
    crate::write_private_atomic(state_dir, QUOTA_FILE, state.to_lines().as_bytes())
}

/// `state_dir/.runner-quota` があれば消す
pub fn remove_quota_state(state_dir: &Path) {
    let _ = std::fs::remove_file(state_dir.join(QUOTA_FILE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("dc-hold-{name}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn hold_round_trip_all_reasons_and_permissions() {
        let t = Tmp::new("rt");
        let reasons = [
            HoldReason::Quota,
            HoldReason::Window,
            HoldReason::ModelWork,
            HoldReason::SandboxUnverified,
            HoldReason::Credits,
            HoldReason::ModeUnset,
            HoldReason::Permissions,
            HoldReason::ToolViolation,
            HoldReason::Config,
            HoldReason::State,
        ];
        for (i, reason) in reasons.into_iter().enumerate() {
            let id = format!("ta-1-{i:03}");
            let meta = HoldMeta {
                reason,
                held_at: 1_763_190_000 + i as i64,
                resume_after: if i % 2 == 0 {
                    Some(1_763_193_600 + i as i64)
                } else {
                    None
                },
                created: 1_763_189_000 + i as i64,
            };
            let p = write_hold(&t.0, &id, &meta).unwrap();
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            assert_eq!(read_hold(&t.0, &id), Some(meta));
            remove_hold(&t.0, &id);
            assert_eq!(read_hold(&t.0, &id), None);
        }
    }

    #[test]
    fn hold_read_is_strict_on_missing_garbage_unknown_and_symlink() {
        let t = Tmp::new("strict");
        assert_eq!(read_hold(&t.0, "missing"), None);

        for (name, body) in [
            ("empty", ""),
            ("garbage", "not a kv file\n"),
            ("unknown_reason", "reason=bogus\nheld_at=1\ncreated=1\n"),
            (
                "unknown_key",
                "reason=quota\nheld_at=1\ncreated=1\nextra=2\n",
            ),
            (
                "dup_key",
                "reason=quota\nreason=quota\nheld_at=1\ncreated=1\n",
            ),
            ("no_held_at", "reason=quota\ncreated=1\n"),
            ("no_created", "reason=quota\nheld_at=1\n"),
            ("bad_int", "reason=quota\nheld_at=abc\ncreated=1\n"),
            (
                "bad_resume",
                "reason=quota\nheld_at=1\nresume_after=x\ncreated=1\n",
            ),
            ("blank_line", "reason=quota\n\nheld_at=1\ncreated=1\n"),
        ] {
            std::fs::write(t.0.join(format!("{name}.hold")), body).unwrap();
            assert_eq!(read_hold(&t.0, name), None, "{name}");
        }

        let target = t.0.join("real.hold");
        std::fs::write(&target, "reason=quota\nheld_at=1\ncreated=1\n").unwrap();
        let link = t.0.join("sym.hold");
        symlink(&target, &link).unwrap();
        assert_eq!(read_hold(&t.0, "sym"), None);
    }

    #[test]
    fn quota_state_round_trip_and_strict_parsing() {
        let t = Tmp::new("quota");
        assert_eq!(read_quota_state(&t.0), QuotaFile::Absent);

        let q = QuotaState {
            entered: 1_763_190_000,
            resume_after: 1_763_194_020,
            level: 2,
        };
        let p = write_quota_state(&t.0, &q).unwrap();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(read_quota_state(&t.0), QuotaFile::Valid(q));

        remove_quota_state(&t.0);
        assert_eq!(read_quota_state(&t.0), QuotaFile::Absent);

        for bad in [
            "",
            "garbage\n",
            "entered=1\nresume_after=2\n",
            "entered=1\nresume_after=2\nlevel=-1\n",
            "entered=1\nresume_after=2\nlevel=0\nextra=1\n",
            "entered=1\nentered=1\nresume_after=2\nlevel=0\n",
        ] {
            std::fs::write(t.0.join(QUOTA_FILE), bad).unwrap();
            assert_eq!(read_quota_state(&t.0), QuotaFile::Unreadable, "{bad:?}");
        }

        let real = t.0.join("real-quota");
        std::fs::write(&real, q.to_lines()).unwrap();
        let _ = std::fs::remove_file(t.0.join(QUOTA_FILE));
        symlink(&real, t.0.join(QUOTA_FILE)).unwrap();
        assert_eq!(read_quota_state(&t.0), QuotaFile::Unreadable);
    }
}
