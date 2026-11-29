//! ICS（RFC 5545）の最小限の読み取り。対応: VEVENT の DTSTART・DTEND・SUMMARY・UID・STATUS・RRULE・EXDATE・RECURRENCE-ID、
//! 行の折り返し（継続行）とエスケープ。時刻は UTC（末尾 Z）・floating（ずれなし）・TZID（設定で許した名前だけ。
//! `utc_offset_min` の固定のずれとして扱う）。終日（VALUE=DATE）は印を付けて返す（話すかはルール側）。
//! RRULE は FREQ=DAILY / WEEKLY（BYDAY）と INTERVAL・COUNT・UNTIL だけ。そのほかは警告して 1 回目だけにする。
use crate::time::{civil_from_days, days_from_civil, weekday};

/// 時刻の読み方（`utc_offset_min` と、固定のずれとして扱ってよい TZID の名前）。
#[derive(Debug, Clone)]
pub struct Zone {
    pub offset_s: i64,
    pub tzids: Vec<String>,
}

/// 1 つの予定（繰り返しを広げる前）。
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub uid: String,
    pub summary: String,
    pub start: i64,
    pub end: Option<i64>,
    pub all_day: bool,
    pub cancelled: bool,
    pub rrule: Option<Rrule>,
    pub exdates: Vec<i64>,
    /// 繰り返しの中の 1 回を差し替えたもの（RECURRENCE-ID の時刻）
    pub recurrence_id: Option<i64>,
    /// 計算の基準のずれ（UTC の予定は 0。曜日・日付の繰り返しはこのずれで数える）
    pub frame_s: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rrule {
    pub daily: bool,
    pub interval: i64,
    pub count: Option<u32>,
    pub until: Option<i64>,
    /// 0 = 月曜 … 6 = 日曜
    pub byday: Vec<u32>,
}

/// 広げた後の 1 回分。
#[derive(Debug, Clone, PartialEq)]
pub struct Occurrence {
    pub uid: String,
    pub summary: String,
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
}

/// 読んだ結果と警告（警告に予定名・URL は入れない。UID の頭だけ）。
#[derive(Debug, Default)]
pub struct Parsed {
    pub events: Vec<Event>,
    pub warnings: Vec<String>,
}

/// 継続行（空白・タブで始まる行）を前の行につなぐ。
pub fn unfold(src: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in src.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if (line.starts_with(' ') || line.starts_with('\t')) && !out.is_empty() {
            out.last_mut().unwrap().push_str(&line[1..]);
        } else if !line.is_empty() {
            out.push(line.to_string());
        }
    }
    out
}

/// TEXT の値のエスケープ（\n \, \; \\）を戻す。
pub fn unescape(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') | Some('N') => o.push('\n'),
                Some(x) => o.push(x),
                None => {}
            }
        } else {
            o.push(c);
        }
    }
    o
}

/// 1 行の（名前, 引数, 値）
type Prop = (String, Vec<(String, String)>, String);

/// 「NAME;P=V;P2=V2:value」を（名前, 引数, 値）に分ける（引数の "…" の中の : ; は区切りにしない）。
fn split_prop(line: &str) -> Option<Prop> {
    let mut q = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => q = !q,
            ':' if !q => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, val) = (&line[..colon], &line[colon + 1..]);
    let mut parts = head.split(';');
    let name = parts.next()?.to_ascii_uppercase();
    let params = parts
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_ascii_uppercase(), v.trim_matches('"').to_string()))
        .collect();
    Some((name, params, val.to_string()))
}

fn param<'a>(ps: &'a [(String, String)], k: &str) -> Option<&'a str> {
    ps.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
}

/// 時刻の値（1 つ）。戻り値は（UNIX 秒, 終日か, 基準のずれ）。
fn parse_dt(v: &str, ps: &[(String, String)], z: &Zone) -> Result<(i64, bool, i64), String> {
    let v = v.trim();
    let all_day = param(ps, "VALUE") == Some("DATE") || (v.len() == 8 && !v.contains('T'));
    let num = |a: usize, b: usize| -> Result<i64, String> {
        v.get(a..b)
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(|| "時刻の形が読めない".to_string())
    };
    let (y, mo, d) = (num(0, 4)?, num(4, 6)?, num(6, 8)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return Err("日付の値がおかしい".into());
    }
    let days = days_from_civil(y, mo as u32, d as u32);
    let (secs, utc) = if all_day {
        (0, false)
    } else {
        if v.as_bytes().get(8) != Some(&b'T') {
            return Err("時刻の形が読めない".into());
        }
        (
            num(9, 11)? * 3600 + num(11, 13)? * 60 + num(13, 15)?,
            v.ends_with('Z'),
        )
    };
    let frame = if utc {
        0
    } else if let Some(tz) = param(ps, "TZID") {
        if z.tzids.iter().any(|t| t == tz) {
            z.offset_s
        } else {
            return Err("対応していない TZID".into());
        }
    } else {
        // floating・終日: 設定のずれ（その土地の時刻）
        z.offset_s
    };
    Ok((days * 86400 + secs - frame, all_day, frame))
}

fn parse_rrule(v: &str, z: &Zone) -> Result<Rrule, String> {
    let mut r = Rrule {
        daily: false,
        interval: 1,
        count: None,
        until: None,
        byday: Vec::new(),
    };
    let mut freq = None;
    for part in v.split(';').filter(|p| !p.is_empty()) {
        let (k, val) = part.split_once('=').ok_or("RRULE の形が読めない")?;
        match k.to_ascii_uppercase().as_str() {
            "FREQ" => freq = Some(val.to_ascii_uppercase()),
            "INTERVAL" => {
                r.interval = val.parse().map_err(|_| "INTERVAL が読めない")?;
                if r.interval < 1 {
                    return Err("INTERVAL が 1 未満".into());
                }
            }
            "COUNT" => r.count = Some(val.parse().map_err(|_| "COUNT が読めない")?),
            "UNTIL" => r.until = Some(parse_dt(val, &[], z)?.0),
            "BYDAY" => {
                for d in val.split(',') {
                    let i = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
                        .iter()
                        .position(|w| *w == d.to_ascii_uppercase())
                        .ok_or("BYDAY の形（1MO などの番号つき）は対応していない")?;
                    r.byday.push(i as u32);
                }
            }
            "WKST" => {}
            other => return Err(format!("RRULE の {other} は対応していない")),
        }
    }
    match freq.as_deref() {
        Some("DAILY") => r.daily = true,
        Some("WEEKLY") => {}
        Some(f) => return Err(format!("FREQ={f} は対応していない")),
        None => return Err("FREQ が無い".into()),
    }
    if r.daily && !r.byday.is_empty() {
        return Err("FREQ=DAILY の BYDAY は対応していない".into());
    }
    Ok(r)
}

fn short_uid(u: &str) -> String {
    u.chars().take(8).collect()
}

/// ICS の文を読む。読めない予定は警告して飛ばす（全体は止めない）。
pub fn parse(src: &str, z: &Zone) -> Parsed {
    let mut p = Parsed::default();
    let mut cur: Option<Vec<Prop>> = None;
    let mut depth = 0usize; // VEVENT の中の VALARM などは読まない
    for line in unfold(src) {
        let Some((name, ps, val)) = split_prop(&line) else {
            continue;
        };
        match (name.as_str(), val.to_ascii_uppercase().as_str()) {
            ("BEGIN", "VEVENT") => {
                cur = Some(Vec::new());
                depth = 0;
            }
            ("BEGIN", _) if cur.is_some() => depth += 1,
            ("END", "VEVENT") => {
                if let Some(props) = cur.take() {
                    match build(&props, z) {
                        Ok((e, w)) => {
                            p.warnings.extend(w);
                            p.events.push(e);
                        }
                        Err((uid, e)) => p
                            .warnings
                            .push(format!("予定 {}… を飛ばした: {e}", short_uid(&uid))),
                    }
                }
            }
            ("END", _) if cur.is_some() => depth = depth.saturating_sub(1),
            _ => {
                if let Some(c) = cur.as_mut() {
                    if depth == 0 {
                        c.push((name, ps, val));
                    }
                }
            }
        }
    }
    p
}

fn build(props: &[Prop], z: &Zone) -> Result<(Event, Vec<String>), (String, String)> {
    let get = |n: &str| props.iter().find(|(a, _, _)| a == n);
    let uid = get("UID").map(|(_, _, v)| v.clone()).unwrap_or_default();
    let e = |m: String| (uid.clone(), m);
    let (_, ps, v) = get("DTSTART").ok_or_else(|| e("DTSTART が無い".into()))?;
    let (start, all_day, frame) = parse_dt(v, ps, z).map_err(e)?;
    let end = match get("DTEND") {
        Some((_, ps, v)) => Some(parse_dt(v, ps, z).map_err(e)?.0),
        None => None,
    };
    let mut warnings = Vec::new();
    let rrule = match get("RRULE") {
        Some((_, _, v)) => match parse_rrule(v, z) {
            Ok(r) => Some(r),
            Err(m) => {
                warnings.push(format!(
                    "予定 {}… の繰り返し: {m}。1 回目だけにする",
                    short_uid(&uid)
                ));
                None
            }
        },
        None => None,
    };
    let mut exdates = Vec::new();
    for (_, ps, v) in props.iter().filter(|(n, _, _)| n == "EXDATE") {
        for one in v.split(',') {
            match parse_dt(one, ps, z) {
                Ok((t, _, _)) => exdates.push(t),
                Err(m) => warnings.push(format!("予定 {}… の EXDATE: {m}", short_uid(&uid))),
            }
        }
    }
    let recurrence_id = match get("RECURRENCE-ID") {
        Some((_, ps, v)) => Some(parse_dt(v, ps, z).map_err(e)?.0),
        None => None,
    };
    let status = get("STATUS").map(|(_, _, v)| v.to_ascii_uppercase());
    Ok((
        Event {
            summary: get("SUMMARY")
                .map(|(_, _, v)| unescape(v))
                .unwrap_or_default(),
            start,
            end,
            all_day,
            cancelled: status.as_deref() == Some("CANCELLED"),
            rrule,
            exdates,
            recurrence_id,
            frame_s: frame,
            uid: uid.clone(),
        },
        warnings,
    ))
}

/// [from, to) に始まる回を広げる（取り消し・EXDATE・差し替え済みの回を除く）。
pub fn occurrences(events: &[Event], from: i64, to: i64) -> Vec<Occurrence> {
    // 差し替え（RECURRENCE-ID）がある回は、元の繰り返しから外す
    let overridden: Vec<(&str, i64)> = events
        .iter()
        .filter_map(|e| e.recurrence_id.map(|r| (e.uid.as_str(), r)))
        .collect();
    let mut out = Vec::new();
    for e in events {
        let dur = e
            .end
            .map(|x| x - e.start)
            .unwrap_or(if e.all_day { 86400 } else { 0 });
        let mut push = |s: i64| {
            if e.cancelled || s < from || s >= to || e.exdates.contains(&s) {
                return;
            }
            if e.recurrence_id.is_none() && overridden.iter().any(|(u, r)| *u == e.uid && *r == s) {
                return;
            }
            out.push(Occurrence {
                uid: e.uid.clone(),
                summary: e.summary.clone(),
                start: s,
                end: s + dur.max(0),
                all_day: e.all_day,
            });
        };
        let Some(r) = &e.rrule else {
            push(e.start);
            continue;
        };
        let until = r.until.unwrap_or(i64::MAX).min(to);
        let local = e.start + e.frame_s;
        let (d0, tod) = (local.div_euclid(86400), local.rem_euclid(86400));
        let mut n = 0u32;
        let step = |d: i64| d * 86400 + tod - e.frame_s;
        if r.daily {
            let mut d = d0;
            for _ in 0..5000 {
                let s = step(d);
                if s > until || r.count.is_some_and(|c| n >= c) {
                    break;
                }
                n += 1;
                push(s);
                d += r.interval;
            }
        } else {
            let days: Vec<u32> = if r.byday.is_empty() {
                vec![weekday(d0)]
            } else {
                let mut b = r.byday.clone();
                b.sort();
                b
            };
            let week0 = d0 - weekday(d0) as i64; // その週の月曜
            'w: for k in 0..1000 {
                let ws = week0 + k * 7 * r.interval;
                for wd in &days {
                    let d = ws + *wd as i64;
                    if d < d0 {
                        continue;
                    }
                    let s = step(d);
                    if s > until || r.count.is_some_and(|c| n >= c) {
                        break 'w;
                    }
                    n += 1;
                    push(s);
                }
            }
        }
    }
    out.sort_by_key(|o| o.start);
    out
}

/// 確かめ用: UNIX 秒を「YYYYMMDDTHHMMSSZ」に。
pub fn fmt_utc(t: i64) -> String {
    let (y, m, d) = civil_from_days(t.div_euclid(86400));
    let s = t.rem_euclid(86400);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        s / 3600,
        (s % 3600) / 60,
        s % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const JST: i64 = 9 * 3600;
    fn z() -> Zone {
        Zone {
            offset_s: JST,
            tzids: vec!["Asia/Tokyo".into()],
        }
    }
    fn cal(body: &str) -> String {
        format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n")
    }
    fn ev(lines: &str) -> String {
        format!("BEGIN:VEVENT\r\n{lines}END:VEVENT\r\n")
    }
    fn t(y: i64, m: u32, d: u32, h: i64, mi: i64) -> i64 {
        days_from_civil(y, m, d) * 86400 + h * 3600 + mi * 60
    }

    #[test]
    fn utc_floating_tzid() {
        let p = parse(
            &cal(&(ev(
                "UID:a\r\nDTSTART:20261105T010000Z\r\nDTEND:20261105T013000Z\r\nSUMMARY:x\r\n",
            ) + &ev("UID:b\r\nDTSTART:20261105T100000\r\nSUMMARY:y\r\n")
                + &ev("UID:c\r\nDTSTART;TZID=Asia/Tokyo:20261105T100000\r\n"))),
            &z(),
        );
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        assert_eq!(p.events[0].start, t(2026, 11, 5, 1, 0));
        assert_eq!(p.events[0].end, Some(t(2026, 11, 5, 1, 30)));
        assert_eq!(
            p.events[1].start,
            t(2026, 11, 5, 1, 0),
            "floating は JST として"
        );
        assert_eq!(
            p.events[2].start,
            t(2026, 11, 5, 1, 0),
            "TZID=Asia/Tokyo は固定の +9 時間"
        );
    }

    #[test]
    fn unknown_tzid_is_skipped_with_warning() {
        let p = parse(
            &cal(&ev("UID:abcdefghijk\r\nDTSTART;TZID=America/New_York:20261105T100000\r\nSUMMARY:秘密の予定\r\n")),
            &z(),
        );
        assert!(p.events.is_empty());
        assert_eq!(p.warnings.len(), 1);
        assert!(p.warnings[0].contains("TZID") && p.warnings[0].contains("abcdefgh…"));
        assert!(!p.warnings[0].contains("秘密"), "警告に予定名を出さない");
    }

    #[test]
    fn folding_and_escape() {
        let p = parse(
            &cal("BEGIN:VEVENT\r\nUID:f\r\nDTSTART:20261105T010000Z\r\nSUMMARY:長い予定\r\n  の名前\\, その2\\; 終わり\\nつぎ\r\nEND:VEVENT\r\n"),
            &z(),
        );
        assert_eq!(p.events[0].summary, "長い予定 の名前, その2; 終わり\nつぎ");
        assert_eq!(unfold("A:1\n\tB\nC:2"), vec!["A:1B", "C:2"]);
    }

    #[test]
    fn all_day_and_cancelled() {
        let p = parse(
            &cal(&(ev("UID:d\r\nDTSTART;VALUE=DATE:20261106\r\nDTEND;VALUE=DATE:20261107\r\nSUMMARY:誕生日\r\n")
                + &ev("UID:e\r\nDTSTART:20261105T010000Z\r\nSTATUS:CANCELLED\r\n"))),
            &z(),
        );
        assert!(p.events[0].all_day);
        assert_eq!(p.events[0].start, t(2026, 11, 6, 0, 0) - JST);
        assert!(p.events[1].cancelled);
        let o = occurrences(&p.events, 0, i64::MAX);
        assert_eq!(o.len(), 1, "取り消しは広げない");
        assert!(o[0].all_day);
    }

    #[test]
    fn valarm_inside_event_is_ignored() {
        let p = parse(
            &cal(&ev("UID:g\r\nDTSTART:20261105T010000Z\r\nBEGIN:VALARM\r\nTRIGGER:-PT15M\r\nDTSTART:20300101T000000Z\r\nEND:VALARM\r\n")),
            &z(),
        );
        assert_eq!(p.events[0].start, t(2026, 11, 5, 1, 0));
    }

    #[test]
    fn rrule_daily_count_interval_and_exdate() {
        let p = parse(
            &cal(&ev("UID:r\r\nDTSTART;TZID=Asia/Tokyo:20261102T090000\r\nRRULE:FREQ=DAILY;INTERVAL=2;COUNT=4\r\nEXDATE;TZID=Asia/Tokyo:20261104T090000\r\n")),
            &z(),
        );
        let o = occurrences(&p.events, 0, i64::MAX);
        let days: Vec<i64> = o
            .iter()
            .map(|x| (x.start + JST) / 86400 - days_from_civil(2026, 11, 2))
            .collect();
        assert_eq!(days, vec![0, 4, 6], "11/2・(11/4 は除外)・11/6・11/8");
    }

    #[test]
    fn rrule_weekly_byday_until() {
        // 2026-11-02 は月曜。月・水・金、11/13 まで
        let p = parse(
            &cal(&ev("UID:w\r\nDTSTART:20261102T000000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR;UNTIL=20261113T000000Z\r\n")),
            &z(),
        );
        let o = occurrences(&p.events, 0, i64::MAX);
        assert_eq!(o.len(), 6);
        assert_eq!(o[5].start, t(2026, 11, 13, 0, 0));
        // 窓で切る
        assert_eq!(
            occurrences(&p.events, t(2026, 11, 5, 0, 0), t(2026, 11, 10, 0, 0)).len(),
            2
        );
    }

    #[test]
    fn rrule_weekly_interval_without_byday() {
        let p = parse(
            &cal(&ev(
                "UID:w2\r\nDTSTART:20261105T000000Z\r\nRRULE:FREQ=WEEKLY;INTERVAL=2;COUNT=3\r\n",
            )),
            &z(),
        );
        let o: Vec<i64> = occurrences(&p.events, 0, i64::MAX)
            .iter()
            .map(|x| x.start)
            .collect();
        assert_eq!(
            o,
            vec![
                t(2026, 11, 5, 0, 0),
                t(2026, 11, 19, 0, 0),
                t(2026, 12, 3, 0, 0)
            ]
        );
    }

    #[test]
    fn unsupported_rrule_warns_and_keeps_first() {
        let p = parse(
            &cal(
                &(ev("UID:m\r\nDTSTART:20261105T000000Z\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\r\n")
                    + &ev("UID:n\r\nDTSTART:20261105T000000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=1MO\r\n")),
            ),
            &z(),
        );
        assert_eq!(p.warnings.len(), 2, "{:?}", p.warnings);
        assert!(p.warnings.iter().all(|w| w.contains("1 回目だけ")));
        assert_eq!(occurrences(&p.events, 0, i64::MAX).len(), 2);
    }

    #[test]
    fn recurrence_id_replaces_one_instance() {
        let p = parse(
            &cal(
                &(ev("UID:s\r\nDTSTART:20261102T000000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\n")
                    + &ev(
                        "UID:s\r\nRECURRENCE-ID:20261103T000000Z\r\nDTSTART:20261103T050000Z\r\n",
                    )),
            ),
            &z(),
        );
        let o: Vec<i64> = occurrences(&p.events, 0, i64::MAX)
            .iter()
            .map(|x| x.start)
            .collect();
        assert_eq!(
            o,
            vec![
                t(2026, 11, 2, 0, 0),
                t(2026, 11, 3, 5, 0),
                t(2026, 11, 4, 0, 0)
            ]
        );
    }

    #[test]
    fn broken_values_do_not_stop_the_rest() {
        let p = parse(
            &cal(&(ev("UID:x\r\nDTSTART:2026XX05T000000Z\r\n")
                + &ev("UID:y\r\nSUMMARY:no start\r\n")
                + &ev("UID:ok\r\nDTSTART:20261105T000000Z\r\n"))),
            &z(),
        );
        assert_eq!(p.events.len(), 1);
        assert_eq!(p.warnings.len(), 2);
        assert_eq!(fmt_utc(t(2026, 11, 5, 1, 2)), "20261105T010200Z");
    }
}
