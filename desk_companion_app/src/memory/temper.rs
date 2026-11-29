use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use super::date::day_number;
use super::reflect::{Counts, Sig};
use super::store::Store;

pub const SULK_GAP_DAYS: i64 = 3;
pub const SULK_LIFT_REPLIES: u64 = 6;
pub const SOFT_WEEK_DAYS: i64 = 7;
pub const SOFT_TALKED_DAYS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Temper {
    Even = 0,
    Sulky = 1,
    Soft = 2,
}

impl Temper {
    pub fn from_u8(n: u8) -> Temper {
        match n {
            1 => Temper::Sulky,
            2 => Temper::Soft,
            _ => Temper::Even,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Temper::Even => "いつもどおり",
            Temper::Sulky => "少しすねている",
            Temper::Soft => "少しやわらかい",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Temper::Even => "",
            Temper::Sulky => SULKY,
            Temper::Soft => SOFT,
        }
    }
}

pub const SULKY: &str = "ここ何日か相手が話しかけてこなかったので、今日は少しだけすねています。はじめのうちは少しそっけなくしてかまいませんが、責めたり理由を問いただしたりはせず、話にはちゃんと付き合ってください。話さなかったことに触れるのは一言だけにしてください。相手が落ち込んでいる・疲れている・具合が悪いときは、すねずにいつもどおり気にかけてください。";

pub const SOFT: &str = "このところ相手と毎日のように話しているので、いつもよりほんの少しだけ態度がやわらかいです。ただし素直になりすぎず、好意や嬉しさは口に出さないでください。";

const ANCHOR_HEAD: &str = "相手の話に、";

pub fn apply(system: &str, t: Temper) -> String {
    let body = t.text();
    if body.is_empty() {
        return system.to_string();
    }
    match system.find(ANCHOR_HEAD) {
        Some(i) => format!("{}{body}{}", &system[..i], &system[i..]),
        None => format!("{}\n{body}", system.trim_end()),
    }
}

pub fn judge(past: &[(i64, Counts)], today: &Counts) -> Temper {
    let talked = |c: &Counts| c.get(Sig::Replied) > 0;
    let Some(gap) = past
        .iter()
        .filter(|(ago, c)| *ago >= 1 && talked(c))
        .map(|(ago, _)| *ago)
        .min()
    else {
        return Temper::Even;
    };
    if gap >= SULK_GAP_DAYS {
        return if today.get(Sig::Replied) < SULK_LIFT_REPLIES {
            Temper::Sulky
        } else {
            Temper::Even
        };
    }
    let mut week = Counts::default();
    let mut days = 0;
    for (_, c) in past
        .iter()
        .filter(|(ago, c)| (1..=SOFT_WEEK_DAYS).contains(ago) && talked(c))
    {
        days += 1;
        week.add(c);
    }
    if days >= SOFT_TALKED_DAYS && week.get(Sig::Denied) <= week.get(Sig::Thanked) {
        Temper::Soft
    } else {
        Temper::Even
    }
}

pub fn decide(store: &Store, today: &str) -> Temper {
    let Some(t) = day_number(today) else {
        return Temper::Even;
    };
    let past: Vec<(i64, Counts)> = store
        .sig_dates()
        .iter()
        .filter_map(|d| day_number(d).map(|n| (t - n, d)))
        .filter(|(ago, _)| *ago >= 1)
        .map(|(ago, d)| (ago, store.read_sig(d)))
        .collect();
    judge(&past, &store.read_sig(today))
}

pub fn load(h: &Arc<AtomicU8>) -> Temper {
    Temper::from_u8(h.load(Ordering::Relaxed))
}

pub fn store_into(h: &Arc<AtomicU8>, t: Temper) -> bool {
    h.swap(t as u8, Ordering::Relaxed) != t as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(replied: u64, thanked: u64, denied: u64) -> Counts {
        let mut c = Counts::default();
        c.0.insert(Sig::Replied, replied);
        c.0.insert(Sig::Thanked, thanked);
        c.0.insert(Sig::Denied, denied);
        c
    }

    #[test]
    fn no_history_is_even() {
        assert_eq!(judge(&[], &Counts::default()), Temper::Even);
        assert_eq!(judge(&[(1, day(0, 0, 0))], &day(3, 0, 0)), Temper::Even);
    }

    #[test]
    fn long_gap_sulks_until_enough_talk_today() {
        let past = [(SULK_GAP_DAYS, day(5, 1, 0)), (10, day(8, 0, 0))];
        assert_eq!(judge(&past, &Counts::default()), Temper::Sulky);
        assert_eq!(judge(&past, &day(SULK_LIFT_REPLIES - 1, 0, 0)), Temper::Sulky);
        assert_eq!(judge(&past, &day(SULK_LIFT_REPLIES, 0, 0)), Temper::Even);
    }

    #[test]
    fn short_gap_does_not_sulk() {
        let past = [(SULK_GAP_DAYS - 1, day(5, 0, 0))];
        assert_eq!(judge(&past, &Counts::default()), Temper::Even);
    }

    #[test]
    fn talking_most_days_this_week_softens() {
        let past: Vec<_> = (1..=SOFT_TALKED_DAYS as i64).map(|n| (n, day(4, 1, 0))).collect();
        assert_eq!(judge(&past, &Counts::default()), Temper::Soft);
        let fewer: Vec<_> = past[..SOFT_TALKED_DAYS - 1].to_vec();
        assert_eq!(judge(&fewer, &Counts::default()), Temper::Even);
    }

    #[test]
    fn older_than_a_week_does_not_count_toward_soft() {
        let past: Vec<_> = (1..=SOFT_TALKED_DAYS as i64 - 1)
            .chain([SOFT_WEEK_DAYS + 1])
            .map(|n| (n, day(4, 1, 0)))
            .collect();
        assert_eq!(judge(&past, &Counts::default()), Temper::Even);
    }

    #[test]
    fn many_denials_keep_it_even() {
        let past: Vec<_> = (1..=SOFT_TALKED_DAYS as i64).map(|n| (n, day(4, 0, 1))).collect();
        assert_eq!(judge(&past, &Counts::default()), Temper::Even);
    }

    #[test]
    fn even_leaves_the_system_unchanged() {
        let s = "あなたはルナです。相手の話に、やさしく、短く返事をしてください。";
        assert_eq!(apply(s, Temper::Even), s);
    }

    #[test]
    fn mood_goes_before_the_reply_sentence_with_or_without_tone() {
        let s = format!("あなたはルナです。{}日本語で。", crate::tone::ANCHOR);
        let a = apply(&s, Temper::Sulky);
        assert_eq!(a, format!("あなたはルナです。{SULKY}{}日本語で。", crate::tone::ANCHOR));
        let toned = crate::tone::apply(&s, crate::tone::Level::Normal);
        let b = apply(&toned, Temper::Soft);
        assert!(b.starts_with(&format!("あなたはルナです。{SOFT}相手の話に、短く返事をしてください。")), "{b}");
        assert!(b.contains(crate::tone::NORMAL));
    }

    #[test]
    fn without_anchor_it_goes_at_the_end() {
        assert_eq!(apply("短く答えて。\n", Temper::Soft), format!("短く答えて。\n{SOFT}"));
    }

    #[test]
    fn decide_reads_sig_files() {
        let tmp = std::env::temp_dir().join(format!("temper-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&tmp);
        let store = Store::open_in(&tmp, false).unwrap();
        assert_eq!(decide(&store, "2026-11-28"), Temper::Even);
        store.count_sig("2026-11-20", &[Sig::Replied]).unwrap();
        assert_eq!(decide(&store, "2026-11-28"), Temper::Sulky);
        for _ in 0..SULK_LIFT_REPLIES {
            store.count_sig("2026-11-28", &[Sig::Replied]).unwrap();
        }
        assert_eq!(decide(&store, "2026-11-28"), Temper::Even);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn handle_reports_changes() {
        let h = Arc::new(AtomicU8::new(0));
        assert!(!store_into(&h, Temper::Even));
        assert!(store_into(&h, Temper::Sulky));
        assert_eq!(load(&h), Temper::Sulky);
    }
}
