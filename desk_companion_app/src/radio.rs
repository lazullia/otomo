//! r55: ラジオふうの時刻の一言（`--radio-briefing`、既定オフ）。
//!
//! 決めた地域の時刻（`--radio-at HH:MM`、既定 08:00。時差はこの機械の地域の時刻）を過ぎたら、1 日（地域の日付）に 1 回だけ、
//! 待っている間に短い「きょうのひとこと」を決めた言い方で話す（LLM は使わない）。話している間は窓の題に `ON AIR` を出す。
//!
//! - 材料: 同じ処理の中ですでに届いているものだけ。外のイベントの入口（`--ext-events`）に今日届いた
//!   カレンダー（`source: cal`）・メール（`source: mail`、`kind: mail_new`）の知らせの**件数**。夜の無音などで捨てたものも数える。
//!   予定名は今の cal-bridge が別の項目として送らないので使わない（文の組み立ては予定名にも対応しているが、今は渡さない）。
//!   件名・本文・送り主は数えるだけで覚えない。ウェブから記事を取らない
//! - 材料が無ければ「きょうの朝のひとこと。いい一日にしようね。」だけ
//! - 字数は `MAX_CHARS` まで
//! - r109: Grok Bot のまとめ（`--grokbot-digest`）があれば、朝の一言で話さなかった話題の文（`grokbot::radio_piece`）を
//!   結びの前に足す（この部分は別に `DIGEST_MAX_CHARS` 字まで。件数・1 件の字数は `grokbot` が絞る）
//! - 発想は myradio（MIT、https://github.com/monoradio102/myradio）の「決めた時刻に流れるローカルのラジオ」。
//!   コード・局名・画像・配信の仕組みは使っていない
use crate::notice::DAY_S;

/// 既定の時刻（地域の 08:00）
pub const DEFAULT_AT_MIN: u32 = 8 * 60;
/// 一言の字数の上限
pub const MAX_CHARS: usize = 150;
/// 予定名を挙げる数・1 つの字数
pub const MAX_TITLES: usize = 3;
pub const TITLE_CHARS: usize = 20;
/// 材料が無いときの一言
pub const FALLBACK: &str = "きょうの朝のひとこと。いい一日にしようね。";
/// r109: まとめの部分の字数の上限（頭・件数のぶんも入れて）
pub const DIGEST_MAX_CHARS: usize = 360;

/// `HH:MM` を 0 時からの分に。
pub fn parse_at(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60 && !s.contains('-')).then_some(h * 60 + m)
}

/// 地域の日付の番号（UNIX 秒 → 日）。
fn local_day(t: i64, offset_s: i64) -> i64 {
    (t + offset_s).div_euclid(DAY_S)
}

/// 一言の材料。`None` はその材料が使えない（入口が無いなど）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sources {
    pub cal_titles: Vec<String>,
    pub cal_count: Option<usize>,
    pub mail_count: Option<usize>,
    /// r109: Grok Bot のまとめの 1 件ずつの文（`grokbot::radio_piece`。無ければ r55 と同じ）
    pub digest: Vec<String>,
    /// r109: 読まなかったまとめの件数（「ほかにN件」）
    pub digest_more: usize,
}

impl Sources {
    pub fn counts(&self) -> (usize, usize, usize) {
        (
            self.cal_titles.len(),
            self.cal_count.unwrap_or(0),
            self.mail_count.unwrap_or(0),
        )
    }
}

fn clean_title(t: &str) -> String {
    let one: String = t
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    one.chars().take(TITLE_CHARS).collect()
}

fn cap(s: String) -> String {
    if s.chars().count() <= MAX_CHARS {
        return s;
    }
    let mut t: String = s.chars().take(MAX_CHARS - 1).collect();
    t.push('…');
    t
}

/// r109: まとめの部分（`DIGEST_MAX_CHARS` 字まで。収まらない件は「ほかに」に回す）
pub fn digest_part(pieces: &[String], more: usize) -> String {
    let head = crate::grokbot::RADIO_HEAD;
    let tail = |n: usize| {
        if n > 0 {
            format!("ほかに{n}件あったよ。")
        } else {
            String::new()
        }
    };
    let mut keep = pieces.len();
    loop {
        let s = format!(
            "{head}{}{}",
            pieces[..keep].concat(),
            tail(more + pieces.len() - keep)
        );
        if s.chars().count() <= DIGEST_MAX_CHARS || keep == 0 {
            return if keep == 0 && more == 0 && pieces.is_empty() {
                String::new()
            } else {
                s
            };
        }
        keep -= 1;
    }
}

/// 一言の文（決めた言い方。`MAX_CHARS` 字まで。r109: まとめがあれば、その部分を結びの前に足す）。
pub fn build_script(src: &Sources, hhmm: &str) -> String {
    let base = build_base(src, hhmm);
    if src.digest.is_empty() && src.digest_more == 0 {
        return base;
    }
    let part = digest_part(&src.digest, src.digest_more);
    let head = format!("{hhmm}、きょうのひとことの時間だよ。");
    let tail = "いい一日にしようね。";
    if base == FALLBACK {
        format!("{head}{part}{tail}")
    } else if let Some(b) = base.strip_suffix(tail) {
        format!("{b}{part}{tail}")
    } else {
        format!("{base}{part}")
    }
}

fn build_base(src: &Sources, hhmm: &str) -> String {
    let titles: Vec<String> = src
        .cal_titles
        .iter()
        .map(|t| clean_title(t))
        .filter(|t| !t.is_empty())
        .take(MAX_TITLES)
        .collect();
    let cal_n = src.cal_count.unwrap_or(0);
    let mail_n = src.mail_count.unwrap_or(0);
    if titles.is_empty() && cal_n == 0 && mail_n == 0 {
        return FALLBACK.to_string();
    }
    let head = format!("{hhmm}、きょうのひとことの時間だよ。");
    let tail = "いい一日にしようね。";
    let mut body = Vec::new();
    if !titles.is_empty() {
        body.push(format!("きょうの予定は、{}。", titles.join("、")));
    } else if cal_n > 0 {
        body.push(format!("予定の知らせが{cal_n}件あったよ。"));
    }
    if mail_n > 0 {
        body.push(format!("メールの知らせが{mail_n}件来てるよ。"));
    }
    let mut s = format!("{head}{}{tail}", body.concat());
    // 長すぎたら予定名を減らす（最後は件数だけ）
    let mut keep = titles.len();
    while s.chars().count() > MAX_CHARS && keep > 1 {
        keep -= 1;
        body[0] = format!("きょうの予定は、{}ほか。", titles[..keep].join("、"));
        s = format!("{head}{}{tail}", body.concat());
    }
    cap(s)
}

/// 今日届いた外の知らせの数え（地域の日付が変わったら 0 に戻す。件数だけで中身は持たない）。
#[derive(Debug, Clone, Default)]
pub struct Tally {
    day: Option<i64>,
    cal: usize,
    mail: usize,
}

/// 時刻の一言の状態（1 日 1 回）。
#[derive(Debug, Clone)]
pub struct Radio {
    pub at_min: u32,
    pub offset_s: i64,
    pub clock: crate::notice::Clock,
    fired_day: Option<i64>,
    tally: Tally,
    /// 外のイベントの入口があるか（無ければ件数は「使えない」）
    pub has_ext: bool,
    /// 後に回している理由（同じ理由を続けて記録しない）
    pub held: Option<&'static str>,
    /// r121: 話した日を残すファイル（地域の日付の番号だけ。0600）。無ければ覚えない（再起動すると今日もう一度話す）
    state: Option<std::path::PathBuf>,
    /// r127: 朝の一言（または夜のメールの知らせ）のすぐ後に続けて話す印。時刻の前でも話す（話したら消す）
    follow: bool,
    /// r127: 夜のメールの知らせで話したメールの数（地域の日付と、そのときの今日の数え）。ラジオでは重ねて数えない
    mail_told: Option<(i64, usize)>,
    /// 声で替えた時刻（地域の日付 `YYYY-MM-DD` か `default`・分。`schedule` の置き場から渡す）
    overrides: Vec<(String, u32)>,
}

impl Radio {
    pub fn new(at_min: u32, clock: crate::notice::Clock, has_ext: bool) -> Self {
        Self {
            at_min,
            offset_s: clock.offset_s,
            clock,
            fired_day: None,
            tally: Tally::default(),
            has_ext,
            held: None,
            state: None,
            follow: false,
            mail_told: None,
            overrides: Vec::new(),
        }
    }

    /// 声で替えた時刻を渡す（地域の日付か `default`・分）
    pub fn set_overrides(&mut self, v: Vec<(String, u32)>) {
        self.overrides = v;
    }

    /// `now` の日の時刻（分）と、声で替えたか（その日の分・ずっとの分）
    fn at_for(&self, now: i64) -> (u32, bool) {
        let date = crate::ext::local_iso(now, self.offset_s);
        crate::schedule::time_on(&self.overrides, &date).map_or((self.at_min, false), |m| (m, true))
    }

    /// r121: 話した日を `p` に残す。前に残した日があれば読む（今日なら今日はもう話さない）。
    /// 読めた日の番号を返す（ファイルが無ければ `None`。中身が日の番号でなければ誤り）
    pub fn keep_in(&mut self, p: std::path::PathBuf) -> Result<Option<i64>, String> {
        let read = std::fs::read_to_string(&p);
        self.state = Some(p);
        let got =
            match read {
                Ok(t) => Some(t.trim().parse::<i64>().map_err(|_| {
                    "前に残した日が読めない（次に話したときに書き直す）".to_string()
                })?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(format!("前に残した日が読めない（{}）", e.kind())),
            };
        if got.is_some() {
            self.fired_day = got;
        }
        Ok(got)
    }

    /// `now` で話してよい時刻か（今日まだ話していない、かつ地域の `at_min` を過ぎた）。
    /// 声で時刻を替えた日は、朝の一言のすぐ後でもその時刻まで待つ（遅らせたいと頼まれたので）
    pub fn due(&self, now: i64) -> bool {
        let day = local_day(now, self.offset_s);
        let min = ((now + self.offset_s).rem_euclid(DAY_S) / 60) as u32;
        let (at, changed) = self.at_for(now);
        self.fired_day != Some(day) && (min >= at || (self.follow && !changed))
    }

    /// r127: 朝の一言を話し終えた。今日まだ話していなければ、時刻の前でもすぐ後に続けて話す
    /// 声で時刻を替えた日は続けない（その時刻まで待つ）
    pub fn follow_next(&mut self, now: i64) -> bool {
        self.follow = !self.fired_today(now) && !self.at_for(now).1;
        self.follow
    }

    /// r127: 朝の一言の続きとして話す番か（話しかけに答えたばかりでも後に回さない）
    pub fn following(&self) -> bool {
        self.follow
    }

    /// r127: 夜のメールの知らせを話すと決めた。今までに数えたメールの知らせは、ラジオでは重ねて言わない
    pub fn mail_told(&mut self, now: i64) {
        self.roll(now);
        self.mail_told = Some((local_day(now, self.offset_s), self.tally.mail));
    }

    /// r109: 今日（地域の日付）もう話したか
    pub fn fired_today(&self, now: i64) -> bool {
        self.fired_day == Some(local_day(now, self.offset_s))
    }

    /// 話した（声の前に印を付ける。黙らせるキーで止めても今日はもう話さない）。
    /// r121: 残すファイルがあれば日の番号を書く。書けなかったら記録に書く文を返す（今日の印はそのまま付ける）
    pub fn fired(&mut self, now: i64) -> Option<String> {
        let day = local_day(now, self.offset_s);
        self.fired_day = Some(day);
        self.follow = false;
        let p = self.state.as_ref()?;
        let tmp = p.with_extension("tmp");
        let w = crate::run::open_private(&tmp, false)
            .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{day}\n").as_bytes()))
            .and_then(|_| std::fs::rename(&tmp, p));
        w.err().map(|e| {
            format!(
                "ラジオの一言: 話した日を残せなかった（{}。再起動すると今日もう一度話す）",
                e.kind()
            )
        })
    }

    /// 今日のメールの知らせの数から、夜のメールの知らせで話した分を引く
    fn mail_new_since_told(&self, now: i64) -> usize {
        match self.mail_told {
            Some((d, n)) if d == local_day(now, self.offset_s) => self.tally.mail.saturating_sub(n),
            _ => self.tally.mail,
        }
    }

    fn roll(&mut self, now: i64) {
        let d = local_day(now, self.offset_s);
        if self.tally.day != Some(d) {
            self.tally = Tally {
                day: Some(d),
                ..Tally::default()
            };
        }
    }

    /// 外のイベントの入口に届いた 1 件を数える（source・kind だけを見る）。
    pub fn saw(&mut self, now: i64, source: &str, kind: &str) {
        self.roll(now);
        match (source, kind) {
            ("cal", "pre_event") => self.tally.cal += 1,
            ("mail", "mail_new") => self.tally.mail += 1,
            _ => {}
        }
    }

    /// 今日の材料。
    pub fn sources(&mut self, now: i64) -> Sources {
        self.roll(now);
        Sources {
            cal_titles: Vec::new(),
            cal_count: self.has_ext.then_some(self.tally.cal),
            mail_count: self.has_ext.then_some(self.mail_new_since_told(now)),
            ..Sources::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::Clock;

    const OFF: i64 = 9 * 3600;
    /// 2026-11-06 00:00 JST
    const DAY0: i64 = 1_793_890_800;

    fn radio() -> Radio {
        Radio::new(DEFAULT_AT_MIN, Clock::simulated(OFF, (7, 0, 0), 1), true)
    }
    fn at(h: i64, m: i64) -> i64 {
        DAY0 + h * 3600 + m * 60
    }

    #[test]
    fn day0_is_local_midnight() {
        assert_eq!((DAY0 + OFF).rem_euclid(DAY_S), 0);
    }

    #[test]
    fn parse_at_accepts_hh_mm_only() {
        assert_eq!(parse_at("08:00"), Some(480));
        assert_eq!(parse_at("7:05"), Some(425));
        assert_eq!(parse_at("23:59"), Some(1439));
        for bad in ["24:00", "08:60", "0800", "", "x:y", "-1:00"] {
            assert_eq!(parse_at(bad), None, "{bad}");
        }
    }

    #[test]
    fn time_gate_once_per_local_day() {
        let mut r = radio();
        assert!(!r.due(at(7, 59)), "時刻の前は話さない");
        assert!(r.due(at(8, 0)));
        r.fired(at(8, 0));
        assert!(!r.due(at(8, 1)), "同じ日の 2 回目は話さない");
        assert!(!r.due(at(23, 59)));
        assert!(!r.due(at(24 + 7, 0)), "次の日も時刻の前は話さない");
        assert!(r.due(at(24 + 8, 30)), "次の日は時刻を過ぎたら話す");
    }

    #[test]
    fn r121_the_day_it_spoke_survives_a_restart() {
        let d = std::env::temp_dir().join(format!("dc-radio-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("radio-state.txt");
        let _ = std::fs::remove_file(&p);
        let mut r = radio();
        assert_eq!(r.keep_in(p.clone()), Ok(None), "初めはファイルが無い");
        assert!(r.due(at(8, 47)));
        assert_eq!(r.fired(at(8, 47)), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(m, 0o600);
        }
        // 再起動（新しく作り直す）: 同じ日はもう話さない、次の日は話す
        let mut r = radio();
        assert!(r.keep_in(p.clone()).unwrap().is_some());
        assert!(!r.due(at(12, 46)), "再起動しても同じ日の 2 回目は話さない");
        assert!(r.due(at(24 + 8, 0)), "次の日は話す");
        // 壊れた中身は誤りを返し、話す（次に話したら書き直す）
        std::fs::write(&p, "x").unwrap();
        let mut r = radio();
        assert!(r.keep_in(p.clone()).is_err());
        assert!(r.due(at(12, 46)));
        assert_eq!(r.fired(at(12, 46)), None);
        assert!(radio().keep_in(p.clone()).unwrap().is_some(), "書き直した");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn r127_follows_the_morning_greeting_even_before_the_time() {
        let mut r = radio();
        assert!(!r.due(at(7, 4)), "時刻の前");
        assert!(r.follow_next(at(7, 5)));
        assert!(
            r.following() && r.due(at(7, 5)),
            "朝の一言の後は時刻の前でも話す"
        );
        r.fired(at(7, 5));
        assert!(
            !r.following() && !r.due(at(8, 0)),
            "話したら今日はもう話さない"
        );
        assert!(!r.follow_next(at(9, 0)), "話した日は続けない");
    }

    #[test]
    fn a_changed_day_waits_for_its_own_time() {
        let mut r = radio();
        // DAY0 は 2026-11-06。次の日だけ 09:30 にした
        r.set_overrides(vec![("2026-11-07".into(), 9 * 60 + 30)]);
        assert!(r.due(at(8, 0)), "替えていない日はいつもどおり");
        r.fired(at(8, 0));
        assert!(!r.due(at(24 + 8, 0)));
        assert!(!r.follow_next(at(24 + 7, 5)), "朝の一言のすぐ後でも続けない");
        assert!(!r.due(at(24 + 9, 29)));
        assert!(r.due(at(24 + 9, 30)));
        r.fired(at(24 + 9, 30));
        assert!(r.due(at(48 + 8, 0)), "次の日はまたいつもどおり");
    }

    #[test]
    fn an_always_time_is_used_every_day_after_the_dated_one() {
        let mut r = radio();
        r.set_overrides(vec![("2026-11-07".into(), 9 * 60 + 30), ("default".into(), 7 * 60)]);
        assert!(!r.due(at(6, 59)));
        assert!(!r.follow_next(at(6, 30)), "ずっとの分を決めたら、朝の一言のすぐ後でも続けない");
        assert!(r.due(at(7, 0)));
        r.fired(at(7, 0));
        assert!(!r.due(at(24 + 7, 0)), "その日の分が先に効く");
        assert!(r.due(at(24 + 9, 30)));
        r.fired(at(24 + 9, 30));
        assert!(r.due(at(48 + 7, 0)));
    }

    #[test]
    fn r127_mail_told_at_night_is_not_counted_again() {
        let mut r = radio();
        r.saw(at(1, 0), "mail", "mail_new");
        r.saw(at(2, 0), "mail", "mail_new");
        r.mail_told(at(7, 4));
        assert_eq!(r.sources(at(7, 5)).mail_count, Some(0));
        r.saw(at(7, 30), "mail", "mail_new");
        assert_eq!(r.sources(at(8, 0)).mail_count, Some(1), "後から来た分だけ");
        // 次の日は数え直す
        r.saw(at(24 + 1, 0), "mail", "mail_new");
        assert_eq!(r.sources(at(24 + 8, 0)).mail_count, Some(1));
    }

    #[test]
    fn late_start_still_fires_once() {
        let mut r = radio();
        assert!(r.due(at(15, 0)));
        r.fired(at(15, 0));
        assert!(!r.due(at(16, 0)));
    }

    #[test]
    fn empty_sources_give_fallback() {
        assert_eq!(build_script(&Sources::default(), "08:00"), FALLBACK);
        let zero = Sources {
            cal_count: Some(0),
            mail_count: Some(0),
            ..Sources::default()
        };
        assert_eq!(build_script(&zero, "08:00"), FALLBACK);
    }

    #[test]
    fn partial_sources() {
        let mail = Sources {
            mail_count: Some(2),
            ..Sources::default()
        };
        let s = build_script(&mail, "08:00");
        assert!(s.contains("メールの知らせが2件"), "{s}");
        assert!(!s.contains("予定"), "{s}");
        let cal = Sources {
            cal_count: Some(1),
            ..Sources::default()
        };
        let s = build_script(&cal, "08:00");
        assert!(s.contains("予定の知らせが1件"), "{s}");
        assert!(!s.contains("メール"), "{s}");
    }

    #[test]
    fn titles_capped_and_cleaned() {
        let src = Sources {
            cal_titles: vec![
                "朝会".into(),
                "  歯医者\n".into(),
                "".into(),
                "買い物".into(),
                "四つ目".into(),
            ],
            cal_count: Some(4),
            mail_count: Some(1),
            ..Sources::default()
        };
        let s = build_script(&src, "08:00");
        assert!(s.contains("朝会、歯医者、買い物。"), "{s}");
        assert!(!s.contains("四つ目"), "{s}");
        let long = Sources {
            cal_titles: vec!["あ".repeat(200), "い".repeat(200), "う".repeat(200)],
            ..Sources::default()
        };
        let s = build_script(&long, "08:00");
        assert!(s.chars().count() <= MAX_CHARS, "{}", s.chars().count());
    }

    #[test]
    fn tally_counts_today_only_and_no_ext_means_unknown() {
        let mut r = radio();
        r.saw(at(2, 0), "mail", "mail_new");
        r.saw(at(3, 0), "mail", "mail_suspicious");
        r.saw(at(4, 0), "cal", "pre_event");
        r.saw(at(5, 0), "ha", "morning");
        let s = r.sources(at(8, 0));
        assert_eq!((s.cal_count, s.mail_count), (Some(1), Some(1)));
        let s = r.sources(at(24 + 8, 0));
        assert_eq!((s.cal_count, s.mail_count), (Some(0), Some(0)));
        let mut n = Radio::new(DEFAULT_AT_MIN, Clock::simulated(OFF, (7, 0, 0), 1), false);
        n.saw(at(2, 0), "mail", "mail_new");
        assert_eq!(n.sources(at(8, 0)), Sources::default());
    }

    #[test]
    fn digest_goes_before_the_tail_and_keeps_counts() {
        let src = Sources {
            cal_count: Some(1),
            mail_count: Some(2),
            digest: vec!["Redditから。題。要約。".into(), "題2。要約2。".into()],
            digest_more: 3,
            ..Sources::default()
        };
        let s = build_script(&src, "08:00");
        assert_eq!(
            s,
            "08:00、きょうのひとことの時間だよ。予定の知らせが1件あったよ。メールの知らせが2件来てるよ。グロックボットのまとめ。Redditから。題。要約。題2。要約2。ほかに3件あったよ。いい一日にしようね。"
        );
        // 件数が無くても、まとめだけで話す
        let only = Sources {
            digest: vec!["題。要約。".into()],
            ..Sources::default()
        };
        assert_eq!(
            build_script(&only, "08:00"),
            "08:00、きょうのひとことの時間だよ。グロックボットのまとめ。題。要約。いい一日にしようね。"
        );
        // まとめが無ければ r55 と同じ
        let none = Sources {
            mail_count: Some(2),
            ..Sources::default()
        };
        assert!(!build_script(&none, "08:00").contains("グロック"));
    }

    #[test]
    fn digest_part_is_capped() {
        let pieces: Vec<String> = (0..10)
            .map(|i| format!("{i}{}。", "あ".repeat(78)))
            .collect();
        let s = digest_part(&pieces, 0);
        assert!(
            s.chars().count() <= DIGEST_MAX_CHARS,
            "{}",
            s.chars().count()
        );
        assert!(s.ends_with("件あったよ。"), "{s}");
        let src = Sources {
            digest: pieces,
            ..Sources::default()
        };
        assert!(build_script(&src, "08:00").chars().count() <= MAX_CHARS + DIGEST_MAX_CHARS);
    }

    #[test]
    fn fired_today_by_local_day() {
        let mut r = radio();
        assert!(!r.fired_today(at(9, 0)));
        r.fired(at(9, 0));
        assert!(r.fired_today(at(23, 0)));
        assert!(!r.fired_today(at(24 + 1, 0)));
    }
}
