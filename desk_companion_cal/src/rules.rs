//! r41: いつ・何を本体へ渡すか。時刻は呼ぶ側の時計（確かめ用の速い時計でも同じ）。
//!
//! - `pre_event`: 予定の `lead_min` 分前（複数可）に 1 回だけ。記録は（UID, 開始, 何分前）。読み直しても重ならない。
//!   予定の時刻が変われば新しい開始として扱い、消えた予定は話さない
//! - 起動した時にすでに過ぎていた時刻は、`grace_s` 秒を過ぎていれば話さない（話し始めの時刻から grace 内だけ）
//! - `min_gap_min`: 前の予定の終わりから この分以内に始まる予定（続けての予定）は話さない。同じ時刻の予定は 1 回にまとめる
//! - 予定名は `include_title: true` のときだけ prompt と fallback に入れる（記録には出さない）
//! - 任意の `in_meeting`: 予定の時間帯かを kind "context"（value busy / free）で変わったときだけ渡す（話さない）
use crate::ics::Occurrence;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq)]
pub struct PreEvent {
    pub enabled: bool,
    pub entity: String,
    /// 何分前（大きい順でなくてよい）
    pub leads_min: Vec<u32>,
    pub grace_s: i64,
    pub include_title: bool,
    pub min_gap_min: u32,
    pub priority: String,
    /// LLM への頼み（{title} は include_title のときだけ埋める）
    pub prompt: String,
    pub prompt_title: String,
    /// 決めた言い方（{min} と {title}）
    pub fallback: String,
    pub fallback_title: String,
}

/// r41: 「短く」だけだと 10 字未満（「あと10分だよ。」の類）になり決めた言い方に戻ったので、準備の一言と 15 字以上を頼む
pub const PROMPT: &str = "まもなく予定の時間になります。値の「あと何分」を数と「分」を付けたまま入れ、準備をうながす言葉を添えて、15文字以上の1文で知らせてください。予定の中身は言わないでください。";
pub const PROMPT_TITLE: &str = "まもなく予定「{title}」の時間になります。予定の名前と、値の「あと何分」を数と「分」を付けたまま入れて、短く知らせてください。";
pub const FALLBACK: &str = "あと{min}分で予定の時間だよ。";
pub const FALLBACK_TITLE: &str = "あと{min}分で{title}の時間だよ。";

impl Default for PreEvent {
    fn default() -> Self {
        Self {
            enabled: true,
            entity: "calendar.ics".into(),
            leads_min: vec![10],
            grace_s: 90,
            include_title: false,
            min_gap_min: 5,
            priority: "normal".into(),
            prompt: PROMPT.into(),
            prompt_title: PROMPT_TITLE.into(),
            fallback: FALLBACK.into(),
            fallback_title: FALLBACK_TITLE.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InMeeting {
    pub enabled: bool,
    pub entity: String,
}

impl Default for InMeeting {
    fn default() -> Self {
        Self {
            enabled: false,
            entity: "calendar.busy".into(),
        }
    }
}

/// 本体へ渡す 1 件。`note` は記録用（予定名を入れない）。kind が空なら渡さず記録だけ（続けての予定など）。
#[derive(Debug, Clone, PartialEq)]
pub struct Fire {
    pub kind: String,
    pub entity: String,
    pub value: String,
    pub prompt: String,
    pub fallback: String,
    pub priority: String,
    pub note: String,
}

impl Fire {
    /// 本体へ渡す形（`desk_companion_bridge::Event`）として見る。
    pub fn event(&self) -> desk_companion_bridge::Event<'_> {
        desk_companion_bridge::Event {
            kind: &self.kind,
            entity: &self.entity,
            value: &self.value,
            prompt: &self.prompt,
            fallback: &self.fallback,
            priority: &self.priority,
        }
    }
}

#[derive(Debug, Default)]
pub struct Engine {
    pub pre: PreEvent,
    pub meeting: InMeeting,
    fired: HashSet<(String, i64, u32)>,
    busy: Option<bool>,
}

/// 予定名を 1 行・40 字までに（制御文字と「」を除く）。
pub fn clean_title(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !matches!(c, '「' | '」' | '{' | '}'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(40)
        .collect()
}

impl Engine {
    pub fn new(pre: PreEvent, meeting: InMeeting) -> Self {
        Self {
            pre,
            meeting,
            ..Default::default()
        }
    }

    /// 覚えている「話した」の数（確かめ用）
    pub fn fired_len(&self) -> usize {
        self.fired.len()
    }

    /// `now` の時点で渡すもの。`occ` は今の予定（読み直した最新）。
    pub fn tick(&mut self, now: i64, occ: &[Occurrence], offset_s: i64) -> Vec<Fire> {
        let mut out = Vec::new();
        if self.meeting.enabled {
            let busy = occ
                .iter()
                .any(|o| !o.all_day && o.start <= now && now < o.end);
            if self.busy != Some(busy) {
                self.busy = Some(busy);
                out.push(Fire {
                    kind: "context".into(),
                    entity: self.meeting.entity.clone(),
                    value: if busy { "busy" } else { "free" }.into(),
                    prompt: "予定の時間帯かどうか（話さない）".into(),
                    fallback: "予定の時間帯の知らせ".into(),
                    priority: "low".into(),
                    note: format!("予定の時間帯: {}", if busy { "busy" } else { "free" }),
                });
            }
        }
        if !self.pre.enabled {
            return out;
        }
        let timed: Vec<&Occurrence> = occ.iter().filter(|o| !o.all_day).collect();
        let mut leads = self.pre.leads_min.clone();
        leads.sort_unstable_by(|a, b| b.cmp(a));
        leads.dedup();
        for lead in leads {
            // この lead の窓に入った予定を、開始の時刻ごとにまとめる
            let mut starts: Vec<i64> = timed
                .iter()
                .filter(|o| {
                    let at = o.start - lead as i64 * 60;
                    at <= now && now < at + self.pre.grace_s.max(1) && now < o.start
                })
                .filter(|o| !self.fired.contains(&(o.uid.clone(), o.start, lead)))
                .map(|o| o.start)
                .collect();
            starts.sort_unstable();
            starts.dedup();
            for s in starts {
                let group: Vec<&&Occurrence> = timed.iter().filter(|o| o.start == s).collect();
                for o in &group {
                    self.fired.insert((o.uid.clone(), o.start, lead));
                }
                let gap = self.pre.min_gap_min as i64 * 60;
                let follows = self.pre.min_gap_min > 0
                    && timed.iter().any(|p| p.start < s && p.end >= s - gap);
                if follows {
                    out.push(Fire {
                        kind: String::new(),
                        entity: String::new(),
                        value: String::new(),
                        prompt: String::new(),
                        fallback: String::new(),
                        priority: String::new(),
                        note: format!(
                            "{} の予定は前の予定に続くので話さない",
                            crate::time::hhmm(s, offset_s)
                        ),
                    });
                    continue;
                }
                let min = ((s - now) + 30) / 60;
                let title = group
                    .iter()
                    .map(|o| clean_title(&o.summary))
                    .find(|t| !t.is_empty())
                    .filter(|_| self.pre.include_title);
                let (mut prompt, fallback) = match &title {
                    Some(t) => (
                        self.pre.prompt_title.replace("{title}", t),
                        self.pre.fallback_title.replace("{title}", t),
                    ),
                    None => (self.pre.prompt.clone(), self.pre.fallback.clone()),
                };
                if group.len() > 1 {
                    prompt.push_str(&format!("同じ時刻に予定が{}件あります。", group.len()));
                }
                out.push(Fire {
                    kind: "pre_event".into(),
                    entity: self.pre.entity.clone(),
                    // 単位を文字で付ける（r41 項目 3: 単位の無い数は秒・時間と取り違えた）
                    value: format!("{min}分"),
                    prompt,
                    fallback: fallback.replace("{min}", &min.to_string()),
                    priority: self.pre.priority.clone(),
                    note: format!(
                        "{lead} 分前（{} の予定、{} 件）",
                        crate::time::hhmm(s, offset_s),
                        group.len()
                    ),
                });
            }
        }
        // 古い記録を捨てる（2 日より前の開始）
        self.fired.retain(|(_, s, _)| *s > now - 2 * 86400);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn o(uid: &str, start: i64, mins: i64) -> Occurrence {
        Occurrence {
            uid: uid.into(),
            summary: "歯医者".into(),
            start,
            end: start + mins * 60,
            all_day: false,
        }
    }
    fn spoken(f: &[Fire]) -> Vec<&Fire> {
        f.iter().filter(|x| x.kind == "pre_event").collect()
    }
    const S: i64 = 1_793_900_000;

    #[test]
    fn once_per_event() {
        let mut e = Engine::new(PreEvent::default(), InMeeting::default());
        let occ = vec![o("a", S, 30)];
        let mut n = 0;
        for t in (S - 1200..S + 60).step_by(5) {
            n += spoken(&e.tick(t, &occ, 0)).len();
        }
        assert_eq!(n, 1);
        let f = e.tick(S - 600, &occ, 0);
        assert!(f.is_empty(), "同じ予定はもう話さない");
    }

    #[test]
    fn value_has_unit_and_no_title_by_default() {
        let mut e = Engine::new(PreEvent::default(), InMeeting::default());
        let f = e.tick(S - 600, &[o("a", S, 30)], 9 * 3600);
        let f = spoken(&f)[0];
        assert_eq!(f.value, "10分");
        assert_eq!(f.fallback, "あと10分で予定の時間だよ。");
        assert!(!f.prompt.contains("歯医者") && !f.note.contains("歯医者"));
        assert_eq!(f.priority, "normal");
    }

    #[test]
    fn include_title_goes_to_prompt_but_not_note() {
        let pre = PreEvent {
            include_title: true,
            ..Default::default()
        };
        let mut e = Engine::new(pre, InMeeting::default());
        let f = e.tick(S - 600, &[o("a", S, 30)], 0);
        let f = spoken(&f)[0];
        assert!(f.prompt.contains("「歯医者」"));
        assert_eq!(f.fallback, "あと10分で歯医者の時間だよ。");
        assert!(!f.note.contains("歯医者"));
    }

    #[test]
    fn several_leads() {
        let pre = PreEvent {
            leads_min: vec![10, 30],
            ..Default::default()
        };
        let mut e = Engine::new(pre, InMeeting::default());
        let occ = vec![o("a", S, 30)];
        let mut vals = Vec::new();
        for t in (S - 3600..S).step_by(10) {
            vals.extend(spoken(&e.tick(t, &occ, 0)).iter().map(|f| f.value.clone()));
        }
        assert_eq!(vals, vec!["30分", "10分"]);
    }

    #[test]
    fn grace_skips_already_passed_on_start() {
        let mut e = Engine::new(PreEvent::default(), InMeeting::default());
        // 起動が 8 分前（10 分前から 120 秒過ぎ。grace 90 秒）: 話さない
        assert!(spoken(&e.tick(S - 480, &[o("a", S, 30)], 0)).is_empty());
        // 起動が 9 分前（60 秒過ぎ）: 話す。値は残りの分
        let mut e = Engine::new(PreEvent::default(), InMeeting::default());
        let f = e.tick(S - 540, &[o("a", S, 30)], 0);
        assert_eq!(spoken(&f)[0].value, "9分");
    }

    #[test]
    fn reload_does_not_repeat_and_follows_changes() {
        let mut e = Engine::new(PreEvent::default(), InMeeting::default());
        assert_eq!(spoken(&e.tick(S - 600, &[o("a", S, 30)], 0)).len(), 1);
        // 読み直し（同じ内容）: 重ならない
        assert!(spoken(&e.tick(S - 590, &[o("a", S, 30)], 0)).is_empty());
        // 予定が 1 時間後ろへ動いた: 新しい開始として 10 分前に話す
        let moved = vec![o("a", S + 3600, 30)];
        assert!(spoken(&e.tick(S - 580, &moved, 0)).is_empty());
        assert_eq!(spoken(&e.tick(S + 3000, &moved, 0)).len(), 1);
        // 消えた予定は話さない
        let mut e = Engine::new(PreEvent::default(), InMeeting::default());
        assert!(spoken(&e.tick(S + 3000, &[], 0)).is_empty());
    }

    #[test]
    fn same_start_is_merged_and_back_to_back_is_quiet() {
        let mut e = Engine::new(PreEvent::default(), InMeeting::default());
        let occ = vec![o("a", S, 30), o("b", S, 60), o("c", S + 1800, 30)];
        let f = e.tick(S - 600, &occ, 0);
        let sp = spoken(&f);
        assert_eq!(sp.len(), 1);
        assert!(sp[0].prompt.contains("2件"));
        // a の終わり（S+1800）ちょうどに始まる c は話さない（記録だけ）
        let f = e.tick(S + 1200, &occ, 0);
        assert!(spoken(&f).is_empty());
        assert!(f.iter().any(|x| x.note.contains("続く")));
        // min_gap_min 0 なら話す
        let pre = PreEvent {
            min_gap_min: 0,
            ..Default::default()
        };
        let mut e = Engine::new(pre, InMeeting::default());
        assert_eq!(spoken(&e.tick(S + 1200, &occ, 0)).len(), 1);
    }

    #[test]
    fn all_day_is_not_spoken_and_in_meeting_context() {
        let mut ad = o("d", S, 1440);
        ad.all_day = true;
        let mut e = Engine::new(
            PreEvent::default(),
            InMeeting {
                enabled: true,
                ..Default::default()
            },
        );
        let occ = vec![ad, o("a", S, 30)];
        let f = e.tick(S - 600, &occ, 0);
        let ctx: Vec<_> = f
            .iter()
            .filter(|x| x.kind == "context")
            .map(|x| x.value.as_str())
            .collect();
        assert_eq!(ctx, vec!["free"], "終日の予定は時間帯に数えない");
        assert_eq!(spoken(&f).len(), 1);
        let f = e.tick(S + 10, &occ, 0);
        assert_eq!(f[0].value, "busy");
        assert!(e.tick(S + 20, &occ, 0).is_empty(), "変わらなければ送らない");
        assert_eq!(e.tick(S + 1800, &occ, 0)[0].value, "free");
    }

    #[test]
    fn title_is_cleaned() {
        assert_eq!(clean_title(" a\nb「x」{title} "), "a bxtitle");
        assert_eq!(clean_title(&"あ".repeat(50)).chars().count(), 40);
    }
}
