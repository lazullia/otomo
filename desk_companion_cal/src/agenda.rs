//! r103: 今日の予定を書き出す（`agenda`、既定はなし）。本体は朝の一言のときだけこのファイルを読む（`--morning-agenda`）。
//!
//! - 形: 1 行目 `date: YYYY-MM-DD`、続けて `- HH:MM〜HH:MM 予定名`（終日は `- 終日 予定名`）。予定名は
//!   `include_title: false` なら「予定」とだけ書く。今日の予定が無ければ日付の行だけ
//! - ファイルは 0600（同じフォルダに書いて置き換える）。中身が変わったときだけ書く。記録には件数だけ
use crate::ics::Occurrence;
use crate::time::{civil_from_days, hhmm};
use std::io::Write;

#[derive(Debug, Clone, PartialEq)]
pub struct Agenda {
    pub file: String,
    pub include_title: bool,
}

/// 1 日に書く上限
pub const MAX_ITEMS: usize = 12;
/// 予定名の上限（字）
pub const TITLE_CHARS: usize = 40;

fn date_of(t: i64, off: i64) -> (i64, String) {
    let day = (t + off).div_euclid(86_400);
    let (y, m, d) = civil_from_days(day);
    (day, format!("{y:04}-{m:02}-{d:02}"))
}

fn clean_title(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(TITLE_CHARS)
        .collect();
    let t = t.trim().to_string();
    if t.is_empty() {
        "予定".into()
    } else {
        t
    }
}

/// `now` の地域の日付の予定を、始まりの順に書いた中身
pub fn render(occ: &[Occurrence], now: i64, off: i64, include_title: bool) -> String {
    let (day, date) = date_of(now, off);
    let (from, to) = (day * 86_400 - off, (day + 1) * 86_400 - off);
    let mut v: Vec<&Occurrence> = occ
        .iter()
        .filter(|o| o.start < to && o.end > from)
        .collect();
    v.sort_by_key(|o| (!o.all_day, o.start));
    let mut s = format!("date: {date}\n");
    for o in v.into_iter().take(MAX_ITEMS) {
        let title = if include_title {
            clean_title(&o.summary)
        } else {
            "予定".into()
        };
        if o.all_day {
            s.push_str(&format!("- 終日 {title}\n"));
        } else {
            s.push_str(&format!(
                "- {}〜{} {title}\n",
                hhmm(o.start, off),
                hhmm(o.end, off)
            ));
        }
    }
    s
}

/// 変わったときだけ書く（0600、置き換え）。書いたら Some(件数)
pub fn write_if_changed(path: &str, body: &str) -> std::io::Result<Option<usize>> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == body) {
        return Ok(None);
    }
    let tmp = format!("{path}.tmp");
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(Some(body.lines().filter(|l| l.starts_with("- ")).count()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn o(s: &str, start: i64, end: i64, all_day: bool) -> Occurrence {
        Occurrence {
            uid: s.into(),
            summary: s.into(),
            start,
            end,
            all_day,
        }
    }
    #[test]
    fn today_only_in_order_with_or_without_titles() {
        let off = 9 * 3600;
        // 2026-11-10 00:00 JST
        let day0 = crate::time::days_from_civil(2026, 11, 10) * 86_400 - off;
        let occ = vec![
            o("面接", day0 + 14 * 3600, day0 + 15 * 3600, false),
            o("歯医者", day0 + 9 * 3600 + 1800, day0 + 10 * 3600, false),
            o("昨日の会", day0 - 3 * 3600, day0 - 3600, false),
            o("祝日", day0, day0 + 86_400, true),
            o(
                "明日の会",
                day0 + 86_400 + 3600,
                day0 + 86_400 + 7200,
                false,
            ),
        ];
        let now = day0 + 7 * 3600;
        assert_eq!(
            render(&occ, now, off, true),
            "date: 2026-11-10\n- 終日 祝日\n- 09:30〜10:00 歯医者\n- 14:00〜15:00 面接\n"
        );
        assert_eq!(
            render(&occ, now, off, false),
            "date: 2026-11-10\n- 終日 予定\n- 09:30〜10:00 予定\n- 14:00〜15:00 予定\n"
        );
        assert_eq!(render(&[], now, off, true), "date: 2026-11-10\n");
    }
    #[test]
    fn writes_0600_only_when_changed() {
        let p = std::env::temp_dir().join(format!("dc-agenda-{}", std::process::id()));
        let p = p.to_str().unwrap();
        let _ = std::fs::remove_file(p);
        assert_eq!(write_if_changed(p, "date: x\n- 1 a\n").unwrap(), Some(1));
        assert_eq!(write_if_changed(p, "date: x\n- 1 a\n").unwrap(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = std::fs::remove_file(p);
    }
}
