//! r56: `cal-bridge --dry-run` の中身。予定の文（ICS）を 1 回読み、この先 `horizon_s` 秒を時計を進めずに
//! なぞって「いつ・何の種類を渡すか」を数える。本体へは送らない。
//! 出すのは数・種類・時刻（今からの相対）だけ。予定名・UID・URL・prompt・fallback は出さない
//! （`include_title: true` でも prompt に予定名が入るだけで、ここでは prompt を出さない）。
use crate::config::Config;
use crate::ics;
use crate::rules::Engine;

/// なぞった結果（予定名を持たない）。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Summary {
    pub events: usize,
    pub recurring: usize,
    pub all_day: usize,
    pub cancelled: usize,
    pub warnings: usize,
    /// この先 `horizon_s` 秒に始まる回（時刻のある予定 / 終日）
    pub upcoming_timed: usize,
    pub upcoming_all_day: usize,
    /// (今からの秒, kind, value)
    pub fires: Vec<(i64, String, String)>,
    /// 渡さず記録だけのもの（続けての予定など）
    pub quiet: usize,
    pub horizon_s: i64,
}

/// `now` から `horizon_s` 秒をなぞる。`Engine` は本番と同じもの（状態はこの中だけ）。
pub fn simulate(text: &str, cfg: &Config, now: i64, horizon_s: i64) -> Summary {
    let zone = ics::Zone {
        offset_s: cfg.utc_offset_min * 60,
        tzids: cfg.tzids.clone(),
    };
    let p = ics::parse(text, &zone);
    let occ = ics::occurrences(&p.events, now - 86400, now + horizon_s + 86400);
    let mut s = Summary {
        events: p.events.len(),
        recurring: p.events.iter().filter(|e| e.rrule.is_some()).count(),
        all_day: p.events.iter().filter(|e| e.all_day).count(),
        cancelled: p.events.iter().filter(|e| e.cancelled).count(),
        warnings: p.warnings.len(),
        horizon_s,
        ..Default::default()
    };
    for o in occ
        .iter()
        .filter(|o| o.start >= now && o.start < now + horizon_s)
    {
        if o.all_day {
            s.upcoming_all_day += 1;
        } else {
            s.upcoming_timed += 1;
        }
    }
    let mut eng = Engine::new(cfg.pre.clone(), cfg.meeting.clone());
    // grace の窓を飛び越さない刻み（本番は 250 ms ごとに見る）
    let step = cfg.pre.grace_s.clamp(1, 30);
    let off = zone.offset_s;
    let mut t = now;
    while t < now + horizon_s {
        for f in eng.tick(t, &occ, off) {
            if f.kind.is_empty() {
                s.quiet += 1;
            } else {
                s.fires.push((t - now, f.kind.clone(), f.value.clone()));
            }
        }
        t += step;
    }
    s
}

fn rel(d: i64) -> String {
    format!("+{:02}:{:02}", d / 3600, (d % 3600) / 60)
}

/// 標準出力に出す行（予定名・URL を含まない）。
pub fn render(s: &Summary, fetch_ms: u128) -> Vec<String> {
    let mut o = vec![
        format!("取得: {fetch_ms} ms（取り元の中身は出さない）"),
        format!(
            "予定: {} 件（繰り返し {}、終日 {}、取り消し {}）、読みの警告 {} 件（中身は出さない）",
            s.events, s.recurring, s.all_day, s.cancelled, s.warnings
        ),
        format!(
            "この先 {} 時間に始まる回: 時刻あり {}、終日 {}",
            s.horizon_s / 3600,
            s.upcoming_timed,
            s.upcoming_all_day
        ),
    ];
    for (d, k, v) in &s.fires {
        o.push(format!("{}\t{k}\t{v}", rel(*d)));
    }
    let n = |k: &str| s.fires.iter().filter(|f| f.1 == k).count();
    o.push(format!(
        "渡すはず: 計 {}（pre_event {}、context {}）、渡さず記録だけ {}。送っていない",
        s.fires.len(),
        n("pre_event"),
        n("context"),
        s.quiet
    ));
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    // 2026-11-06 09:45 JST
    const NOW: i64 = 1_793_925_900;

    fn sample() -> String {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../examples/calendar/sample.ics"
        );
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn sample_counts_and_no_titles() {
        let cfg = config::parse(
            r#"{"socket":"s","source":{"ics_file":"x"},"in_meeting":{"enabled":true},"pre_event":{"include_title":true}}"#,
        )
        .unwrap();
        let s = simulate(&sample(), &cfg, NOW, 6 * 3600);
        assert_eq!(s.events, 6);
        assert_eq!(s.recurring, 1);
        assert_eq!(s.cancelled, 1);
        // 10:00 の 10 分前（09:50）に 1 回。10:30 の予定は続けてなので記録だけ。14:00 の定例の 10 分前
        let pre: Vec<_> = s.fires.iter().filter(|f| f.1 == "pre_event").collect();
        assert_eq!(pre.len(), 2, "{s:?}");
        assert_eq!(pre[0].0, 300);
        assert_eq!(pre[0].2, "10分");
        assert!(s.quiet >= 1);
        assert!(s.fires.iter().any(|f| f.1 == "context" && f.2 == "busy"));
        let all = render(&s, 12).join("\n");
        assert!(!all.contains("架空"), "{all}");
        assert!(all.contains("+00:05\tpre_event\t10分"), "{all}");
        assert!(all.contains("送っていない"));
    }
}
