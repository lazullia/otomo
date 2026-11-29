//! 記憶の日付の計算（地域の日付・ISO 週・月）。

use super::*;

/// UNIX 秒と時差から地域の日付（YYYY-MM-DD）
pub fn date_of(unix_s: i64, offset_s: i64) -> String {
    let days = (unix_s + offset_s).div_euclid(86_400);
    let (y, m, d) = civil(days);
    format!("{y:04}-{m:02}-{d:02}")
}

pub(super) fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// YYYY-MM-DD を 1970-01-01 からの日数に（形が違えば None）
pub fn day_number(date: &str) -> Option<i64> {
    let p: Vec<&str> = date.split('-').collect();
    if p.len() != 3 || p[0].len() != 4 || p[1].len() != 2 || p[2].len() != 2 {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// 何日前かを言葉に（1 → 昨日、2 → おととい、それ以外 → N日前）
pub fn ago_label(days: i64) -> String {
    match days {
        1 => "昨日".into(),
        2 => "おととい".into(),
        n => format!("{n}日前"),
    }
}

pub(super) fn ymd_of_day(day: i64) -> (i64, u32, u32) {
    civil(day)
}

/// 1970-01-01 は木曜。`dow` 0 が木曜
pub(super) fn thursday_of(day: i64) -> i64 {
    let delta = match day.rem_euclid(7) {
        0 => 0,
        1 => -1,
        2 => -2,
        3 => -3,
        4 => 3,
        5 => 2,
        _ => 1,
    };
    day + delta
}

/// その年の第 1 週の木曜（1 月 4 日を含む週）
pub(super) fn week1_thursday(year: i64) -> Option<i64> {
    let jan4 = day_number(&format!("{year:04}-01-04"))?;
    Some(thursday_of(jan4))
}

/// ローカル日付の ISO 週（木曜が属する年）。`2026-W45`。タイムゾーンは呼び出し側が `date_of` で吸収する
pub fn iso_week(date: &str) -> Option<String> {
    let thu = thursday_of(day_number(date)?);
    let (y, _, _) = ymd_of_day(thu);
    let first = week1_thursday(y)?;
    let week = (thu - first).div_euclid(7) + 1;
    (1..=53)
        .contains(&week)
        .then(|| format!("{y:04}-W{week:02}"))
}

/// `2026-W45` を（年, 週）に。存在しない週は None
pub fn parse_week(id: &str) -> Option<(i64, u32)> {
    let (y, w) = id.split_once("-W")?;
    if y.len() != 4 || w.len() != 2 {
        return None;
    }
    let y: i64 = y.parse().ok()?;
    let w: u32 = w.parse().ok()?;
    let thu = week1_thursday(y)? + (i64::from(w) - 1) * 7;
    let (yy, _, _) = ymd_of_day(thu);
    (yy == y && (1..=53).contains(&w)).then_some((y, w))
}

/// `2026-11`（日は含めない）
pub fn parse_month(id: &str) -> Option<(i64, u32)> {
    let (y, m) = id.split_once('-')?;
    if y.len() != 4 || m.len() != 2 || id.matches('-').count() != 1 {
        return None;
    }
    let y: i64 = y.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    (1..=12).contains(&m).then_some((y, m))
}

pub fn week_monday(id: &str) -> Option<i64> {
    let (y, w) = parse_week(id)?;
    Some(week1_thursday(y)? + (i64::from(w) - 1) * 7 - 3)
}

pub fn week_sunday(id: &str) -> Option<i64> {
    Some(week_monday(id)? + 6)
}

/// その週の木曜の暦月。月をまたぐ週はこちらへ入れる
pub fn week_month(id: &str) -> Option<String> {
    let thu = week_monday(id)? + 3;
    let (y, m, _) = ymd_of_day(thu);
    Some(format!("{y:04}-{m:02}"))
}

pub fn prev_week_id(today: &str) -> Option<String> {
    let mon = week_monday(&iso_week(today)?)?;
    iso_week(&date_of((mon - 1) * 86_400, 0))
}

pub fn prev_month_id(today: &str) -> Option<String> {
    let (y, m, _) = ymd_of_day(day_number(today)?);
    if m == 1 {
        Some(format!("{:04}-12", y - 1))
    } else {
        Some(format!("{y:04}-{:02}", m - 1))
    }
}

/// その月に属する週（木曜の月）の、最後の日曜。月のロールアップはこの日の翌日以降
pub fn month_last_sunday(month: &str) -> Option<i64> {
    let (y, m) = parse_month(month)?;
    let first = day_number(&format!("{y:04}-{m:02}-01"))?;
    let next = if m == 12 {
        day_number(&format!("{:04}-01-01", y + 1))?
    } else {
        day_number(&format!("{y:04}-{:02}-01", m + 1))?
    };
    let mut last = None;
    let mut d = first;
    while d < next {
        if let Some(id) = iso_week(&date_of(d * 86_400, 0)) {
            if week_month(&id).as_deref() == Some(month) {
                last = week_sunday(&id);
            }
        }
        d += 1;
    }
    last
}

pub(super) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
