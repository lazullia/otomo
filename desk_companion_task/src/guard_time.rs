//! Gemini ワーカー（PR-5 後半）: JST（固定 UTC+9）の時間帯判定とモデル作業の印（B8）。
//! 外部のタイムゾーン DB は使わない。エラー本文やパスは持たない。
use std::path::Path;
use std::time::UNIX_EPOCH;

/// JST = 固定 UTC+9（秒）
pub const JST_OFFSET_S: i64 = 9 * 3600;
/// 1 日の秒数
pub const SECS_PER_DAY: i64 = 86_400;
/// モデル作業の印を有効とみなす最大経過秒数（12 時間）
pub const MODEL_WORK_MAX_AGE_S: i64 = 12 * 3600;
/// モデル作業の印の読み込み上限（バイト）
const MAX_MARKER_BYTES: u64 = 256;

/// `"HH:MM-HH:MM"` を解析して `(開始分, 終了分)`（0..1440、開始 < 終了、同日のみ）を返す
pub fn parse_window(s: &str) -> Option<(u16, u16)> {
    let b = s.as_bytes();
    if b.len() != 11 || b[2] != b':' || b[5] != b'-' || b[8] != b':' {
        return None;
    }
    let two = |hi: u8, lo: u8| -> Option<u16> {
        if hi.is_ascii_digit() && lo.is_ascii_digit() {
            Some(u16::from(hi - b'0') * 10 + u16::from(lo - b'0'))
        } else {
            None
        }
    };
    let sh = two(b[0], b[1])?;
    let sm = two(b[3], b[4])?;
    let eh = two(b[6], b[7])?;
    let em = two(b[9], b[10])?;
    if sh >= 24 || sm >= 60 || eh >= 24 || em >= 60 {
        return None;
    }
    let start_min = sh * 60 + sm;
    let end_min = eh * 60 + em;
    if start_min >= end_min {
        return None;
    }
    Some((start_min, end_min))
}

/// `now`（UNIX 秒）が属する JST の 00:00:00 の UNIX 秒
pub fn jst_day_start_unix(now: i64) -> i64 {
    let jst = i128::from(now) + i128::from(JST_OFFSET_S);
    let sec_of_day = jst.rem_euclid(i128::from(SECS_PER_DAY)) as i64;
    now.saturating_sub(sec_of_day)
}

/// `now` がいずれかの静かな時間帯 `[start - margin, end)`（JST）に入っていれば、
/// 再開してよい時刻（窓の終わりの UNIX 秒）を返す。複数の窓に重なれば最も遅い終わりを返す。
pub fn quiet_block(now: i64, quiet: &[String], margin_min: u64) -> Option<i64> {
    let day_start = jst_day_start_unix(now);
    let margin_s = (margin_min as i64).saturating_mul(60);
    let mut resume: Option<i64> = None;
    for w in quiet {
        let Some((start_min, end_min)) = parse_window(w) else {
            continue;
        };
        let start_s = i64::from(start_min) * 60;
        let end_s = i64::from(end_min) * 60;
        for day_offset in [0_i64, SECS_PER_DAY] {
            let win_start = day_start.saturating_add(day_offset).saturating_add(start_s);
            let win_end = day_start.saturating_add(day_offset).saturating_add(end_s);
            let block_start = win_start.saturating_sub(margin_s);
            if now >= block_start && now < win_end {
                resume = Some(match resume {
                    Some(prev) => prev.max(win_end),
                    None => win_end,
                });
            }
        }
    }
    resume
}

/// `now` と同じ JST 日の中で、`now` より真に後ろにある最も早い窓の開始時刻（余裕なし、UNIX 秒）。無ければ `None`。
pub fn next_window_start(now: i64, quiet: &[String]) -> Option<i64> {
    let day_start = jst_day_start_unix(now);
    let mut best: Option<i64> = None;
    for w in quiet {
        let Some((start_min, _)) = parse_window(w) else {
            continue;
        };
        let win_start = day_start.saturating_add(i64::from(start_min) * 60);
        if win_start > now {
            best = Some(match best {
                Some(prev) => prev.min(win_start),
                None => win_start,
            });
        }
    }
    best
}

/// モデル作業の印（`model-work.busy`）の状態
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelWorkStatus {
    /// 印が無い、または通常ファイルでない
    Absent,
    /// 経過が 12 時間以内（`age <= 43200`）なので作業中
    Busy,
    /// 経過が 12 時間より古い（`age > 43200`）ので無視
    Stale,
}

/// モデル作業の印を読む（通常ファイルのみ対象。中身は開始 UNIX 秒、読めない・壊れているときは mtime へフォールバック）
pub fn check_model_work_marker(path: &Path, now: i64) -> ModelWorkStatus {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return ModelWorkStatus::Absent;
    };
    if !meta.file_type().is_file() {
        return ModelWorkStatus::Absent;
    }
    let parsed = if meta.len() <= MAX_MARKER_BYTES {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
    } else {
        None
    };
    let started_at = parsed.or_else(|| {
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
    });
    match started_at {
        Some(ts) if now.saturating_sub(ts) > MODEL_WORK_MAX_AGE_S => ModelWorkStatus::Stale,
        // 読めない（mtime も取れない）場合は安全側で作業中扱い
        _ => ModelWorkStatus::Busy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir()
                .join(format!("dc-guard-time-{name}-{}-{n}", std::process::id()));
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
    fn parse_window_valid_and_invalid() {
        assert_eq!(parse_window("01:00-06:00"), Some((60, 360)));
        assert_eq!(parse_window("00:00-23:59"), Some((0, 1439)));
        assert_eq!(parse_window("00:00-00:01"), Some((0, 1)));
        for bad in [
            "",
            "01:00",
            "06:00-01:00",
            "01:00-01:00",
            "1:00-6:00",
            "01:00 - 06:00",
            " 01:00-06:00",
            "01:00-06:00 ",
            "24:00-25:00",
            "23:00-24:00",
            "01:60-06:00",
            "01:00-06:60",
            "ab:cd-ef:gh",
            "01:00/06:00",
        ] {
            assert_eq!(parse_window(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn jst_conversion_and_default_window_edge_cases() {
        // 2025-11-15T00:00:00Z = 1_763_164_800 = 2025-11-15 09:00:00 JST
        // 2025-11-15 00:00:00 JST = 2025-11-14T15:00:00Z = 1_763_132_400
        let utc_midnight = 1_763_164_800_i64;
        let jst_day = 1_763_132_400_i64;
        assert_eq!(crate::iso_utc(utc_midnight), "2025-11-15T00:00:00Z");
        assert_eq!(crate::iso_utc(jst_day), "2025-11-14T15:00:00Z");
        assert_eq!(jst_day_start_unix(utc_midnight), jst_day);
        assert_eq!(jst_day_start_unix(jst_day), jst_day);
        assert_eq!(jst_day_start_unix(jst_day - 1), jst_day - SECS_PER_DAY);

        let quiet = vec!["01:00-06:00".to_string()];
        let end_0600 = jst_day + 6 * 3600;

        // 00:44 は開始可、00:44:59 も開始可
        assert_eq!(quiet_block(jst_day + 44 * 60, &quiet, 15), None);
        assert_eq!(quiet_block(jst_day + 44 * 60 + 59, &quiet, 15), None);
        // 00:45..01:00（余裕）は保留、resume_after は 06:00 JST
        assert_eq!(quiet_block(jst_day + 45 * 60, &quiet, 15), Some(end_0600));
        assert_eq!(quiet_block(jst_day + 46 * 60, &quiet, 15), Some(end_0600));
        assert_eq!(
            quiet_block(jst_day + 60 * 60 - 1, &quiet, 15),
            Some(end_0600)
        );
        // 01:00..05:59:59 は保留
        assert_eq!(quiet_block(jst_day + 60 * 60, &quiet, 15), Some(end_0600));
        assert_eq!(
            quiet_block(jst_day + 5 * 3600 + 59 * 60, &quiet, 15),
            Some(end_0600)
        );
        assert_eq!(quiet_block(end_0600 - 1, &quiet, 15), Some(end_0600));
        // 06:00 は開始可
        assert_eq!(quiet_block(end_0600, &quiet, 15), None);
        // 余裕 0 分では 00:59:59 は開始可、01:00:00 から保留
        assert_eq!(quiet_block(jst_day + 3600 - 1, &quiet, 0), None);
        assert_eq!(quiet_block(jst_day + 3600, &quiet, 0), Some(end_0600));

        // 余裕が日をまたぐ窓（00:10-02:00、余裕 15 分 -> 前日 23:55 から保留）
        let early = vec!["00:10-02:00".to_string()];
        assert_eq!(quiet_block(jst_day - 6 * 60, &early, 15), None);
        assert_eq!(
            quiet_block(jst_day - 5 * 60, &early, 15),
            Some(jst_day + 2 * 3600)
        );
    }

    #[test]
    fn next_window_start_within_same_jst_day() {
        let jst_day = 1_763_132_400_i64;
        let quiet = vec!["13:00-14:00".to_string(), "01:00-06:00".to_string()];
        assert_eq!(
            next_window_start(jst_day + 44 * 60, &quiet),
            Some(jst_day + 3600)
        );
        assert_eq!(
            next_window_start(jst_day + 3600 - 1, &quiet),
            Some(jst_day + 3600)
        );
        // 01:00 ちょうどは真に後ろではないので次の 13:00
        assert_eq!(
            next_window_start(jst_day + 3600, &quiet),
            Some(jst_day + 13 * 3600)
        );
        assert_eq!(
            next_window_start(jst_day + 6 * 3600, &quiet),
            Some(jst_day + 13 * 3600)
        );
        // 13:00 以降は同日に窓が無いので None
        assert_eq!(next_window_start(jst_day + 13 * 3600, &quiet), None);
        assert_eq!(next_window_start(jst_day + 23 * 3600, &quiet), None);
    }

    #[test]
    fn model_work_marker_fresh_stale_garbled_and_non_regular() {
        let t = Tmp::new("marker");
        let p = t.0.join("model-work.busy");
        let now = 1_763_190_000_i64;

        // 不在
        assert_eq!(check_model_work_marker(&p, now), ModelWorkStatus::Absent);

        // ちょうど 12 時間（43200 秒）は作業中
        std::fs::write(&p, format!("{}\n", now - MODEL_WORK_MAX_AGE_S)).unwrap();
        assert_eq!(check_model_work_marker(&p, now), ModelWorkStatus::Busy);

        // 12 時間より古い（43201 秒）は無視（Stale）
        std::fs::write(&p, format!("{}\n", now - MODEL_WORK_MAX_AGE_S - 1)).unwrap();
        assert_eq!(check_model_work_marker(&p, now), ModelWorkStatus::Stale);

        // 壊れた中身は mtime にフォールバック（作りたての mtime なら Busy、12 時間後なら Stale）
        std::fs::write(&p, "not-a-unix-timestamp\n").unwrap();
        let mtime = std::fs::metadata(&p)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert_eq!(check_model_work_marker(&p, mtime), ModelWorkStatus::Busy);
        assert_eq!(
            check_model_work_marker(&p, mtime + MODEL_WORK_MAX_AGE_S),
            ModelWorkStatus::Busy
        );
        assert_eq!(
            check_model_work_marker(&p, mtime + MODEL_WORK_MAX_AGE_S + 1),
            ModelWorkStatus::Stale
        );

        // シンボリックリンク・ディレクトリは通常ファイルでないため Absent
        let link = t.0.join("link.busy");
        symlink(&p, &link).unwrap();
        assert_eq!(
            check_model_work_marker(&link, mtime),
            ModelWorkStatus::Absent
        );
        let dir = t.0.join("dir.busy");
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(
            check_model_work_marker(&dir, mtime),
            ModelWorkStatus::Absent
        );
    }
}
