//! r117: 外のイベントの夜間の無音（`--ext-quiet`）の間に届いたメールの知らせを、捨てずに取っておく
//! （`--ext-night-mail-hold`、既定オフ）。オーナー了承 2026-11-12 08:02「案 C」。
//!
//! - 取っておくのは mail-bridge の `mail_new`・`mail_suspicious` の件数と、登録した送り主の呼び名（イベントの `value`。
//!   `mailcal` と同じく `inbox::clean` で字の種類と長さを絞り、`mailcal::MAX_NAMES` 人・`mailcal::NAME_CHARS` 字まで）だけ。
//!   件名・本文・アドレスは届かないし持たない
//! - 置き場はメモリの中だけ（状態ファイルは作らない）。立て直すと取っておいた分は消える。夜の間に立て直すことはまれで、
//!   送り主の呼び名をディスクに新しく書く場所を増やさないほうを選んだ（`mailcal` の今日の数えもメモリだけ）
//! - 話すのは決めた言い方（LLM の頼みには入れない。呼び名は信用しない文なので、LLM に指示として読まれないように）:
//!   1. 朝の一言（ha-bridge の `morning`）を話すと決めたとき、その後ろに足す（r109 の `digest_tail` と同じ形）
//!   2. 朝の一言がその日に来なければ、夜間の無音が明けてから `--ext-night-mail-wait` 分（既定 120）たったあとの、
//!      最初に話してよい時（会話中・集中・黙らせている・ポモドーロの作業中などは待つ。`run::night_mail_hold`）
//! - 取っておいた分は「明ける朝の日付」に結ぶ（22:00-07:00 なら 11 日 23 時と 12 日 2 時のメールはどちらも 12 日の分）。
//!   その日のうちに話せなかった分は、次の日になったら捨てる（次の夜の分と混ぜない）
//! - 話すと決めたときに空にする（止めても・割り込まれても言い直さない。二度話さない）
//! - `mailcal`（`--ask-mailcal`）の今日の数えは変えない: 夜の分も今までどおり届いた日の数えに入る（取っておいても、話しても、
//!   増やさず減らさない）。これは「届いた数」、こちらは「まだ話していない夜の分」で、別の数え
use crate::ext::QuietSpan;
use crate::mailcal::{MAX_NAMES, NAME_CHARS};

const DAY_S: i64 = 86_400;
/// 朝の一言を待つ時間の既定（分。夜間の無音が明けてから）
pub const DEFAULT_WAIT_MIN: i64 = 120;

/// 取っておくイベントか（mail-bridge の新着・怪しいメールの知らせ）
pub fn is_held_kind(source: &str, kind: &str) -> bool {
    source == "mail" && matches!(kind, "mail_new" | "mail_suspicious")
}

/// 取っておいた夜の分
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Held {
    /// 明ける朝の地域の日付（`YYYY-MM-DD`）
    pub day: String,
    /// その日の地域の 0 時（UNIX 秒）。これから 1 日のうちだけ話す
    pub day_start: i64,
    /// 夜間の無音が明ける時刻（UNIX 秒）
    pub quiet_end: i64,
    pub new: u32,
    pub suspicious: u32,
    /// 登録した送り主の呼び名（届いた順、重ねない、`MAX_NAMES` 人まで）
    pub names: Vec<String>,
    /// 呼び名が無い・上限で入らなかった新着がある
    pub others: bool,
}

impl Held {
    pub fn count(&self) -> u32 {
        self.new + self.suspicious
    }
}

/// 話すと決めた分
#[derive(Debug, Clone, PartialEq)]
pub struct Taken {
    /// 話す決めた文
    pub text: String,
    /// 新着の件数
    pub new: u32,
    /// 怪しいメールの件数
    pub suspicious: u32,
}

impl Taken {
    pub fn count(&self) -> u32 {
        self.new + self.suspicious
    }
}

#[derive(Debug, Clone)]
pub struct NightMail {
    /// 夜間の無音が明けてから、朝の一言を待つ秒数
    pub wait_s: i64,
    /// 地域の時差（秒）
    pub offset_s: i64,
    held: Option<Held>,
    /// 後に回した理由（同じ理由を何度も記録に出さない）
    pub why: Option<&'static str>,
}

impl NightMail {
    pub fn new(wait_min: i64, offset_s: i64) -> Self {
        Self {
            wait_s: wait_min.max(0) * 60,
            offset_s,
            held: None,
            why: None,
        }
    }

    pub fn held(&self) -> Option<&Held> {
        self.held.as_ref()
    }

    fn sod(&self, t: i64) -> i64 {
        (t + self.offset_s).rem_euclid(DAY_S)
    }

    /// 夜間の無音の間に届いたメールの知らせを取っておく（取っておくものでなければ false）。
    /// `t` は夜間の無音の時間の中の時刻。前の日の分が残っていれば捨て、その件数を `notes` に書く
    pub fn hold(
        &mut self,
        t: i64,
        quiet: &QuietSpan,
        source: &str,
        kind: &str,
        value: &str,
        notes: &mut Vec<String>,
    ) -> bool {
        if !is_held_kind(source, kind) {
            return false;
        }
        // 明ける時刻: 今から次に end_min になるところ
        let end = i64::from(quiet.end_min) * 60;
        let quiet_end = t + (end - self.sod(t)).rem_euclid(DAY_S);
        let day_start = quiet_end - self.sod(quiet_end);
        self.expire(t, notes);
        if self.held.as_ref().is_some_and(|h| h.day_start != day_start) {
            let old = self.held.take().unwrap_or_default();
            notes.push(format!(
                "夜のメールの知らせ: {} の分（{} 件）を話せないまま次の夜になったので捨てた",
                old.day,
                old.count()
            ));
        }
        let h = self.held.get_or_insert_with(|| Held {
            day: crate::memory::date_of(quiet_end, self.offset_s),
            day_start,
            quiet_end,
            ..Default::default()
        });
        if kind == "mail_new" {
            h.new = h.new.saturating_add(1);
            let n = crate::inbox::clean(value, NAME_CHARS);
            if n.is_empty() {
                h.others = true;
            } else if !h.names.contains(&n) {
                if h.names.len() < MAX_NAMES {
                    h.names.push(n);
                } else {
                    h.others = true;
                }
            }
        } else {
            h.suspicious = h.suspicious.saturating_add(1);
        }
        true
    }

    /// その日を過ぎた分を捨てる
    pub fn expire(&mut self, now: i64, notes: &mut Vec<String>) {
        if self
            .held
            .as_ref()
            .is_some_and(|h| now >= h.day_start + DAY_S)
        {
            let old = self.held.take().unwrap_or_default();
            notes.push(format!(
                "夜のメールの知らせ: {} の分（{} 件）をその日のうちに話せなかったので捨てた",
                old.day,
                old.count()
            ));
        }
    }

    /// 朝の一言に足す分（その日の分があれば空にして返す）
    pub fn take_morning(&mut self, now: i64, notes: &mut Vec<String>) -> Option<Taken> {
        self.expire(now, notes);
        if self.held.as_ref().is_none_or(|h| now < h.day_start) {
            return None;
        }
        self.why = None;
        self.held.take().map(|h| taken(&h))
    }

    /// 朝の一言を待つ時間が過ぎたか（その日の分があり、無音が明けて `wait_s` たった。今が無音の中でない）
    pub fn due(&self, now: i64, quiet: Option<&QuietSpan>) -> bool {
        let Some(h) = self.held.as_ref() else {
            return false;
        };
        let in_quiet = quiet.is_some_and(|q| q.contains((self.sod(now) / 60) as u32));
        now >= h.quiet_end + self.wait_s && now < h.day_start + DAY_S && !in_quiet
    }

    /// 朝の一言が来なかったときに話す分（`due` のときだけ。空にして返す）
    pub fn take_due(&mut self, now: i64, quiet: Option<&QuietSpan>) -> Option<Taken> {
        if !self.due(now, quiet) {
            return None;
        }
        self.why = None;
        self.held.take().map(|h| taken(&h))
    }
}

fn taken(h: &Held) -> Taken {
    Taken {
        text: say(h),
        new: h.new,
        suspicious: h.suspicious,
    }
}

/// 話す決めた文（例「夜のあいだにメールが3件来てたよ。田中さん、佐藤さんから。」）
pub fn say(h: &Held) -> String {
    let mut s = String::new();
    if h.new > 0 {
        s.push_str(&format!("夜のあいだにメールが{}件来てたよ。", h.new));
        if !h.names.is_empty() {
            let who = h
                .names
                .iter()
                .map(|n| format!("{n}さん"))
                .collect::<Vec<_>>()
                .join("、");
            s.push_str(&format!(
                "{who}{}から。",
                if h.others { "などの人" } else { "" }
            ));
        }
    }
    if h.suspicious > 0 {
        if h.new > 0 {
            s.push_str(&format!(
                "怪しいメールの知らせも{}件あったよ。開かないでね。",
                h.suspicious
            ));
        } else {
            s.push_str(&format!(
                "夜のあいだに怪しいメールの知らせが{}件来てたよ。開かないでね。",
                h.suspicious
            ));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-11-11 21:00 JST
    const T: i64 = 1_794_398_400;
    const OFF: i64 = 9 * 3600;
    const H: i64 = 3600;

    fn q() -> QuietSpan {
        QuietSpan::parse("22:00-07:00").unwrap()
    }

    fn nm() -> NightMail {
        NightMail::new(DEFAULT_WAIT_MIN, OFF)
    }

    #[test]
    fn holds_only_mail_and_ties_to_the_coming_morning() {
        let mut m = nm();
        let mut notes = Vec::new();
        assert!(!m.hold(T + 2 * H, &q(), "ha", "seat", "on", &mut notes));
        assert!(!m.hold(T + 2 * H, &q(), "mail", "mail_other", "", &mut notes));
        assert!(!m.hold(T + 2 * H, &q(), "cal", "mail_new", "", &mut notes));
        assert!(m.held().is_none());
        // 11 日 23 時と 12 日 2 時は、どちらも 12 日の朝の分
        assert!(m.hold(T + 2 * H, &q(), "mail", "mail_new", "田中", &mut notes));
        assert!(m.hold(T + 5 * H, &q(), "mail", "mail_new", "佐藤", &mut notes));
        assert!(m.hold(T + 5 * H, &q(), "mail", "mail_suspicious", "", &mut notes));
        let h = m.held().unwrap();
        assert_eq!(h.day, "2026-11-12");
        assert_eq!((h.new, h.suspicious), (2, 1));
        assert_eq!(h.quiet_end, T + 10 * H, "12 日 7 時");
        assert!(notes.is_empty());
    }

    #[test]
    fn names_are_cleaned_capped_and_deduped() {
        let mut m = nm();
        let mut notes = Vec::new();
        m.hold(
            T + 2 * H,
            &q(),
            "mail",
            "mail_new",
            "<script>\u{1b}[31m佐藤",
            &mut notes,
        );
        m.hold(
            T + 2 * H,
            &q(),
            "mail",
            "mail_new",
            &"あ".repeat(100),
            &mut notes,
        );
        m.hold(T + 2 * H, &q(), "mail", "mail_new", "田中", &mut notes);
        m.hold(T + 2 * H, &q(), "mail", "mail_new", "田中", &mut notes);
        let h = m.held().unwrap();
        assert!(h
            .names
            .iter()
            .all(|n| !n.contains('<') && !n.contains('\u{1b}')));
        assert_eq!(h.names[1].chars().count(), NAME_CHARS);
        assert_eq!(h.names.len(), 3, "同じ人は重ねない");
        assert!(!h.others);
        for i in 0..10 {
            m.hold(
                T + 2 * H,
                &q(),
                "mail",
                "mail_new",
                &format!("人{i}"),
                &mut notes,
            );
        }
        let h = m.held().unwrap();
        assert_eq!(h.names.len(), MAX_NAMES);
        assert_eq!(h.new, 14);
        assert!(h.others);
        let s = say(h);
        assert!(s.contains("14件") && s.contains("などの人から"), "{s}");
        assert!(!s.contains('<'), "{s}");
    }

    #[test]
    fn sentence_shapes() {
        let mut h = Held {
            new: 3,
            names: vec!["田中".into()],
            ..Default::default()
        };
        assert_eq!(say(&h), "夜のあいだにメールが3件来てたよ。田中さんから。");
        h.others = true;
        assert_eq!(
            say(&h),
            "夜のあいだにメールが3件来てたよ。田中さんなどの人から。"
        );
        h.names.clear();
        assert_eq!(say(&h), "夜のあいだにメールが3件来てたよ。");
        h.suspicious = 1;
        assert!(say(&h).ends_with("怪しいメールの知らせも1件あったよ。開かないでね。"));
        let h = Held {
            suspicious: 2,
            ..Default::default()
        };
        assert_eq!(
            say(&h),
            "夜のあいだに怪しいメールの知らせが2件来てたよ。開かないでね。"
        );
    }

    #[test]
    fn morning_takes_once() {
        let mut m = nm();
        let mut notes = Vec::new();
        m.hold(T + 2 * H, &q(), "mail", "mail_new", "田中", &mut notes);
        m.hold(T + 3 * H, &q(), "mail", "mail_new", "", &mut notes);
        // 前の日（11 日 23:30）の朝の一言には足さない
        assert!(m.take_morning(T + 2 * H + 1800, &mut notes).is_none());
        // 12 日 7:30 の朝の一言
        let t = m.take_morning(T + 10 * H + 1800, &mut notes).unwrap();
        assert_eq!(t.count(), 2);
        assert_eq!(
            t.text,
            "夜のあいだにメールが2件来てたよ。田中さんなどの人から。"
        );
        // 二度話さない（朝の一言の二度目も、明けた後の空いた時も）
        assert!(m.take_morning(T + 11 * H, &mut notes).is_none());
        assert!(m.take_due(T + 13 * H, Some(&q())).is_none());
        assert!(m.held().is_none());
    }

    #[test]
    fn morning_inside_quiet_then_more_mail_is_told_later() {
        // 朝の一言が無音の例外で 6:30 に来て、6:45 にまたメールが来た
        let mut m = nm();
        let mut notes = Vec::new();
        m.hold(T + 5 * H, &q(), "mail", "mail_new", "田中", &mut notes);
        assert!(m.take_morning(T + 9 * H + 1800, &mut notes).is_some());
        m.hold(
            T + 9 * H + 2700,
            &q(),
            "mail",
            "mail_new",
            "佐藤",
            &mut notes,
        );
        let t = m.take_due(T + 12 * H, Some(&q())).unwrap();
        assert_eq!(t.text, "夜のあいだにメールが1件来てたよ。佐藤さんから。");
    }

    #[test]
    fn no_morning_waits_then_due() {
        let mut m = nm();
        let mut notes = Vec::new();
        m.hold(T + 2 * H, &q(), "mail", "mail_suspicious", "", &mut notes);
        // 無音の間（12 日 6 時）・明けてすぐ（7 時）・待つ時間の中（8:59）はまだ
        assert!(!m.due(T + 9 * H, Some(&q())));
        assert!(!m.due(T + 10 * H, Some(&q())));
        assert!(!m.due(T + 12 * H - 60, Some(&q())));
        // 9 時（7 時 + 120 分）を過ぎたら話してよい
        assert!(m.due(T + 12 * H, Some(&q())));
        // 待つ時間 0 なら明けてすぐ
        let mut z = NightMail::new(0, OFF);
        z.hold(T + 2 * H, &q(), "mail", "mail_new", "", &mut notes);
        assert!(z.due(T + 10 * H, Some(&q())));
        assert!(!z.due(T + 10 * H - 60, Some(&q())));
        let t = m.take_due(T + 12 * H, Some(&q())).unwrap();
        assert_eq!(t.suspicious, 1);
        assert!(m.take_due(T + 12 * H, Some(&q())).is_none());
    }

    #[test]
    fn old_day_is_discarded() {
        let mut m = nm();
        let mut notes = Vec::new();
        m.hold(T + 2 * H, &q(), "mail", "mail_new", "田中", &mut notes);
        // 12 日のうちに話せず、13 日 0 時を過ぎた
        m.expire(T + 27 * H, &mut notes);
        assert!(m.held().is_none());
        assert!(
            notes.last().unwrap().contains("2026-11-12") && notes.last().unwrap().contains("1 件")
        );
        assert!(
            notes.iter().all(|n| !n.contains("田中")),
            "呼び名は記録に出さない"
        );
        // 12 日の夜（23 時）に次の分が来たら、話していない 12 日の分は捨てて 13 日の分にする
        let mut notes = Vec::new();
        m.hold(T + 2 * H, &q(), "mail", "mail_new", "田中", &mut notes);
        m.hold(T + 26 * H, &q(), "mail", "mail_new", "佐藤", &mut notes);
        assert_eq!(notes.len(), 1, "{notes:?}");
        let h = m.held().unwrap();
        assert_eq!((h.day.as_str(), h.new), ("2026-11-13", 1));
        assert_eq!(h.names, vec!["佐藤".to_string()]);
        // 12 日の朝の一言にはもう足さない（次の夜の分はその朝まで）
        assert!(m.take_morning(T + 12 * H, &mut notes).is_none());
    }
}
