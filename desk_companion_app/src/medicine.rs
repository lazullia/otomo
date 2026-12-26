//! 夜のお薬の飲み忘れ防止（`--medicine`、既定オフ）
//!
//! - 決めた時刻（既定 20:00）に一言。「飲んだ」と聞いたらその日はおしまいにして、時刻を記録に書き、
//!   Discord の置き場（`report_dir`）があればオーナーだけの所にも残す
//! - 返事が無ければ 15 分おきに、最大 3 回まで言う。3 回言っても聞けなければ Discord（オーナーだけの所）に書く。
//!   そのあと席に戻ってきたら（seat / return）、もう一度だけ聞く（1 晩に 3 回まで）。23:00 からは言わない
//! - 次の朝（05:00〜12:00）の最初の着席で、昨日の記録が無ければ「昨日の夜のお薬、飲めた？」と聞く（答えを記録したら Discord にも残す）
//! - 「薬飲んだっけ？」には記録から答える（2 回飲まないように）
//!
//! 「その日」は 05:00 で替わる（夜中に飲んだ分はその前の晩の分）。記録は日付・時刻だけ（ほかの言葉は持たない）

use std::path::PathBuf;

/// 「その日」が替わる時刻（地域の時刻、秒）
pub const DAY_SHIFT_S: i64 = 5 * 3600;
/// 記録に残す日数
pub const KEEP_DAYS: usize = 60;
/// 一言のあと、「うん」「はい」だけの答えを受ける長さ（秒）
pub const ANSWER_S: i64 = 600;
/// 席に戻ってから聞くまで（秒。先に「おかえり」を話すため）
pub const ARRIVAL_DELAY_S: i64 = 60;
/// 戻ってきたときに聞く回数の上限（1 晩）
pub const ARRIVAL_MAX: u32 = 3;

pub const CUES: [&str; 3] = [
    "お薬の時間だよ。飲んだら教えてね。",
    "お薬、もう飲んだ？",
    "お薬まだかな？飲んだら「飲んだよ」って教えてね。",
];
pub const ARRIVAL_CUE: &str = "そういえば、お薬はもう飲んだ？";
pub const MORNING_CUE: &str = "昨日の夜のお薬、飲めた？";

#[derive(Debug, Clone)]
pub struct MedCfg {
    /// 一言の時刻（地域の 0 時からの分）
    pub at_min: u32,
    /// 言い直すまで（秒）
    pub every_s: i64,
    /// 言う回数
    pub tries: u32,
    /// この時刻（分）からは言わない
    pub stop_min: u32,
    /// 朝に昨日の分を聞く時間（分、始め・終わり）
    pub morning: (u32, u32),
    /// 記録のファイル（無ければメモリの中だけ）
    pub state: Option<PathBuf>,
    /// Discord への報告の置き場（discord-bridge の report_dir。無ければ書かない）
    pub report_dir: Option<PathBuf>,
}

impl Default for MedCfg {
    fn default() -> Self {
        Self {
            at_min: 20 * 60,
            every_s: 15 * 60,
            tries: 3,
            stop_min: 23 * 60,
            morning: (5 * 60, 12 * 60),
            state: None,
            report_dir: None,
        }
    }
}

/// `HH:MM` → 分
pub fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

#[derive(Debug, Clone, PartialEq)]
enum Rec {
    /// 飲んだ（どう聞いたか。例「20:05に」。空なら時刻は聞いていない）
    Taken(String),
    /// 朝に聞いて、飲めなかったと聞いた
    Missed,
}

/// 聞いた文の中身
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Intent {
    Took,
    NotYet,
    Ask,
}

/// どの晩の答えを待っているか
#[derive(Debug, Clone, PartialEq)]
enum Await {
    Tonight,
    Yesterday(String),
}

pub struct Medicine {
    pub clock: crate::notice::Clock,
    cfg: MedCfg,
    /// (その日, 記録) と、朝に聞いた日・Discord に書いた日・使い始めた日
    recs: Vec<(String, Rec)>,
    asked: Vec<String>,
    notified: Vec<String>,
    since: String,
    // 今晩の分（メモリの中だけ。その日が替わったら戻す）
    day: String,
    tries: u32,
    last_cue: Option<i64>,
    arrival_due: Option<i64>,
    arrivals: u32,
    cue: Option<String>,
    awaiting: Option<(Await, i64)>,
    /// 声で替えた時刻（その日か `default`・分。`schedule` の置き場から渡す）
    overrides: Vec<(String, u32)>,
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !"、。,.!！「」『』…ー〜~".contains(*c))
        .map(|c| if c == '?' { '？' } else { c })
        .collect()
}

fn has_any(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}

const MED_WORDS: &[&str] = &["薬", "くすり", "クスリ"];
const NO_WORDS: &[&str] = &[
    "飲んでない", "のんでない", "飲んでな", "飲んでません", "飲めてない", "飲めなかった",
    "のめなかった", "飲み忘れ", "忘れ", "まだ", "これから", "あとで", "後で", "いいえ", "ううん",
];
const YES_WORDS: &[&str] = &[
    "飲んだ", "のんだ", "飲みました", "のみました", "飲めた", "のめた", "飲んでる", "飲んでき",
    "飲んど", "飲んである", "飲みおわ", "飲み終わ",
];
const ASK_WORDS: &[&str] = &["っけ", "？", "かな", "どうだっ", "教えて", "記録"];
const SHORT_YES: &[&str] = &["うん", "はい", "ええ", "大丈夫", "だいじょうぶ", "飲んだ", "のんだ"];

/// 聞いた文を読む。`waiting` は一言のすぐあと（「うん」「まだ」だけでも答えと取る）、
/// `pending` は今晩まだ聞けていない（「飲んだ」の言い方なら薬の言葉が無くても取る）
pub fn intent(heard: &str, waiting: bool, pending: bool) -> Option<Intent> {
    let s = norm(heard);
    if s.is_empty() {
        return None;
    }
    let med = has_any(&s, MED_WORDS);
    let short = s.chars().count() <= 12;
    if med {
        if has_any(&s, ASK_WORDS) && !has_any(&s, &["飲んだよ", "飲みました"]) {
            return Some(Intent::Ask);
        }
        if has_any(&s, NO_WORDS) {
            return Some(Intent::NotYet);
        }
        if has_any(&s, YES_WORDS) {
            return Some(Intent::Took);
        }
        return None;
    }
    if !(waiting || pending) || !short {
        return None;
    }
    if has_any(&s, &["っけ"]) {
        return Some(Intent::Ask);
    }
    if has_any(&s, NO_WORDS) {
        return waiting.then_some(Intent::NotYet);
    }
    if has_any(&s, YES_WORDS) && !s.contains('？') {
        return Some(Intent::Took);
    }
    if waiting && SHORT_YES.iter().any(|w| s.starts_with(w)) && s.chars().count() <= 8 {
        return Some(Intent::Took);
    }
    None
}

impl Medicine {
    /// 記録のファイルがあれば読む。記録の一言も返す
    pub fn new(clock: crate::notice::Clock, cfg: MedCfg, t: i64) -> (Self, Option<String>) {
        let mut m = Self {
            clock,
            cfg,
            recs: Vec::new(),
            asked: Vec::new(),
            notified: Vec::new(),
            since: String::new(),
            day: String::new(),
            tries: 0,
            last_cue: None,
            arrival_due: None,
            arrivals: 0,
            cue: None,
            awaiting: None,
            overrides: Vec::new(),
        };
        let today = m.day_of(t);
        let mut note = None;
        if let Some(p) = m.cfg.state.clone() {
            match std::fs::read_to_string(&p) {
                Ok(text) => {
                    m.load(&text);
                    note = Some(format!("お薬: 記録を読んだ（{} 日分）", m.recs.len()));
                }
                Err(_) => note = Some("お薬: 記録はまだ無い（今日から付ける）".into()),
            }
        }
        if m.since.is_empty() {
            m.since = today.clone();
            m.save();
        }
        m.day = today;
        (m, note)
    }

    pub fn describe(&self) -> String {
        format!(
            "{:02}:{:02} に一言、{} 分おきに {} 回まで。{:02}:{:02} からは言わない。記録 {}、Discord {}",
            self.cfg.at_min / 60,
            self.cfg.at_min % 60,
            self.cfg.every_s / 60,
            self.cfg.tries,
            self.cfg.stop_min / 60,
            self.cfg.stop_min % 60,
            if self.cfg.state.is_some() { "あり" } else { "なし（メモリだけ）" },
            if self.cfg.report_dir.is_some() { "あり" } else { "なし" },
        )
    }

    fn load(&mut self, text: &str) {
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["since", d] => self.since = d.to_string(),
                ["taken", d, when] => self.set(d, Rec::Taken(when.to_string())),
                ["taken", d] => self.set(d, Rec::Taken(String::new())),
                ["missed", d] => self.set(d, Rec::Missed),
                ["asked", d] => self.asked.push(d.to_string()),
                ["notified", d] => self.notified.push(d.to_string()),
                _ => {}
            }
        }
    }

    fn save(&mut self) {
        trim(&mut self.recs, |r| &r.0);
        trim(&mut self.asked, |d| d);
        trim(&mut self.notified, |d| d);
        let Some(p) = self.cfg.state.as_ref() else {
            return;
        };
        let mut s = format!("since\t{}\n", self.since);
        for (d, r) in &self.recs {
            match r {
                Rec::Taken(w) => s.push_str(&format!("taken\t{d}\t{w}\n")),
                Rec::Missed => s.push_str(&format!("missed\t{d}\n")),
            }
        }
        self.asked.iter().for_each(|d| s.push_str(&format!("asked\t{d}\n")));
        self.notified.iter().for_each(|d| s.push_str(&format!("notified\t{d}\n")));
        let _ = write_private(p, &s);
    }

    fn set(&mut self, day: &str, r: Rec) {
        self.recs.retain(|(d, _)| d != day);
        self.recs.push((day.to_string(), r));
        self.recs.sort_by(|a, b| a.0.cmp(&b.0));
    }

    fn rec(&self, day: &str) -> Option<&Rec> {
        self.recs.iter().find(|(d, _)| d == day).map(|(_, r)| r)
    }

    /// その日（`YYYY-MM-DD`）のお薬を飲んだと聞いたか
    pub fn taken_on(&self, day: &str) -> bool {
        matches!(self.rec(day), Some(Rec::Taken(_)))
    }

    /// その日（05:00 で替わる）`YYYY-MM-DD`
    pub fn day_of(&self, t: i64) -> String {
        crate::ext::local_iso(t - DAY_SHIFT_S, self.clock.offset_s)[..10].to_string()
    }

    fn minute(&self, t: i64) -> u32 {
        ((t + self.clock.offset_s).rem_euclid(crate::notice::DAY_S) / 60) as u32
    }

    /// いつもの一言の時刻（分）
    pub fn usual_at(&self) -> u32 {
        self.cfg.at_min
    }

    /// これより後は言わない時刻（分）
    pub fn stop_min(&self) -> u32 {
        self.cfg.stop_min
    }

    /// 声で替えた時刻を渡す（その日か `default`・分）
    pub fn set_overrides(&mut self, v: Vec<(String, u32)>) {
        self.overrides = v;
    }

    /// 今晩の一言の時刻（分。声で替えた日はその時刻）
    fn at_min(&self) -> u32 {
        crate::schedule::time_on(&self.overrides, &self.day).unwrap_or(self.cfg.at_min)
    }

    fn in_evening(&self, t: i64) -> bool {
        let m = self.minute(t);
        m >= self.at_min() && m < self.cfg.stop_min
    }

    fn taken_tonight(&self) -> bool {
        matches!(self.rec(&self.day), Some(Rec::Taken(_)))
    }

    /// 今晩まだ聞けていない（一言をもう言った）
    pub fn pending(&self) -> bool {
        self.tries > 0 && !self.taken_tonight()
    }

    fn waiting(&self, t: i64) -> bool {
        self.awaiting.as_ref().is_some_and(|(_, until)| t <= *until)
    }

    /// 時刻を進める。記録に書く行を返す
    /// その日が替わったら、今晩の分を戻す
    fn roll(&mut self, t: i64) {
        let today = self.day_of(t);
        if today != self.day {
            self.day = today;
            self.tries = 0;
            self.last_cue = None;
            self.arrival_due = None;
            self.arrivals = 0;
            if matches!(self.awaiting, Some((Await::Tonight, _))) {
                self.awaiting = None;
            }
        }
    }

    pub fn tick(&mut self, t: i64) -> Vec<String> {
        let mut notes = Vec::new();
        self.roll(t);
        if self.taken_tonight() || !self.in_evening(t) {
            self.arrival_due = None;
            return notes;
        }
        let since_cue = self.last_cue.map_or(i64::MAX, |c| t - c);
        if self.cue.is_none() && self.tries < self.cfg.tries && since_cue >= self.cfg.every_s {
            self.cue = Some(CUES[(self.tries as usize).min(CUES.len() - 1)].to_string());
            self.tries += 1;
            self.last_cue = Some(t);
            notes.push(format!(
                "お薬: {} 回目の一言（{}）。空いたときに話す",
                self.tries,
                self.clock.hhmm(t)
            ));
        } else if self.tries >= self.cfg.tries
            && since_cue >= self.cfg.every_s
            && !self.notified.contains(&self.day)
        {
            let day = self.day.clone();
            self.notified.push(day);
            self.save();
            notes.push(match self.report(t) {
                Ok(true) => "お薬: 3 回言っても聞けなかったので、Discord に書いた".into(),
                Ok(false) => "お薬: 3 回言っても聞けなかった（Discord の置き場が無いので書かない）".into(),
                Err(e) => format!("お薬: Discord への報告が書けなかった（{e}）"),
            });
        }
        if let Some(due) = self.arrival_due {
            if t >= due && self.cue.is_none() {
                self.arrival_due = None;
                self.arrivals += 1;
                self.cue = Some(ARRIVAL_CUE.into());
                self.last_cue = Some(t);
                notes.push(format!(
                    "お薬: 戻ってきたのでもう一度聞く（{} 回目、{}）",
                    self.arrivals,
                    self.clock.hhmm(t)
                ));
            }
        }
        notes
    }

    /// 席に着いた・戻ってきた（seat / return / morning）。朝なら昨日の分を聞く。記録に書く行を返す
    pub fn arrived(&mut self, t: i64) -> Option<String> {
        self.roll(t);
        let m = self.minute(t);
        if m >= self.cfg.morning.0 && m < self.cfg.morning.1 {
            let yd = self.day_of(t - crate::notice::DAY_S);
            if yd >= self.since
                && self.rec(&yd).is_none()
                && !self.asked.contains(&yd)
                && self.cue.is_none()
            {
                self.asked.push(yd.clone());
                self.save();
                self.cue = Some(MORNING_CUE.into());
                self.awaiting = Some((Await::Yesterday(yd.clone()), t + ANSWER_S));
                return Some(format!("お薬: 昨日（{yd}）の記録が無いので、朝に聞く"));
            }
            return None;
        }
        if self.pending()
            && self.in_evening(t)
            && self.arrivals < ARRIVAL_MAX
            && self.arrival_due.is_none()
        {
            self.arrival_due = Some(t + ARRIVAL_DELAY_S);
            return Some("お薬: 戻ってきたので、少ししたらもう一度聞く".into());
        }
        None
    }

    pub fn has_cue(&self) -> bool {
        self.cue.is_some()
    }

    /// 一言を取る（取ったら、そのあとの短い答えを受ける）
    pub fn take_cue(&mut self, t: i64) -> Option<String> {
        let c = self.cue.take()?;
        if c != MORNING_CUE {
            self.awaiting = Some((Await::Tonight, t + ANSWER_S));
        }
        Some(c)
    }

    /// 聞いた文がお薬のことなら、決めた文で答える（記録も付け、置き場があれば Discord にも残す）
    pub fn answer(&mut self, heard: &str, t: i64) -> Option<(Intent, String)> {
        self.answer_with_notes(heard, t).map(|(i, s, _)| (i, s))
    }

    /// 聞いた文がお薬のことなら、決めた文と記録ログ行を返す
    pub fn answer_with_notes(&mut self, heard: &str, t: i64) -> Option<(Intent, String, Vec<String>)> {
        self.roll(t);
        let waiting = self.waiting(t);
        let i = intent(heard, waiting, self.pending())?;
        let s = norm(heard);
        let yesterday_word = s.contains("昨日") || s.contains("きのう") || s.contains("昨夜");
        let morning_wait = match &self.awaiting {
            Some((Await::Yesterday(d), until)) if t <= *until => Some(d.clone()),
            _ => None,
        };
        let yd = self.day_of(t - crate::notice::DAY_S);
        let m = self.minute(t);
        let morning = m >= self.cfg.morning.0 && m < 15 * 60;
        let hhmm = self.clock.hhmm(t);
        let mut notes = Vec::new();
        let text = match i {
            Intent::Ask => {
                let (label, day) = if yesterday_word {
                    ("昨日", yd)
                } else {
                    ("今日", self.day.clone())
                };
                match self.rec(&day) {
                    Some(Rec::Taken(w)) if w.is_empty() => format!("{label}は飲んだって聞いてるよ。"),
                    Some(Rec::Taken(w)) => format!("{label}は{w}飲んだって聞いてるよ。"),
                    Some(Rec::Missed) => format!("{label}は飲めなかったって聞いてるよ。"),
                    None if label == "今日" && m < self.at_min() && m >= self.cfg.morning.0 => {
                        format!(
                            "今日はまだ聞いてないよ。お薬は{}ごろだね。",
                            crate::schedule::say_hm(self.at_min())
                        )
                    }
                    None => format!("{label}は飲んだって聞いてないよ。"),
                }
            }
            Intent::Took => {
                // 朝の問いの答え・「昨日」と言った・朝に言った（昨日の分が無いとき）は昨日の晩の分
                let target = if let Some(d) = morning_wait.clone() {
                    Some((d, String::new()))
                } else if yesterday_word || (morning && self.rec(&yd).is_none()) {
                    let when = if yesterday_word { String::new() } else { format!("次の日の{hhmm}に") };
                    Some((yd.clone(), when))
                } else if morning {
                    None
                } else {
                    Some((self.day.clone(), format!("{hhmm}に")))
                };
                match target {
                    None => "昨日の夜の分はもう聞いてるよ。今日の分は夜にね。".into(),
                    Some((d, when)) => {
                        if let Some(Rec::Taken(w)) = self.rec(&d) {
                            let w = if w.is_empty() { String::new() } else { w.clone() };
                            format!(
                                "{}はもう{w}飲んだって聞いてるよ。2回飲んでないか気をつけてね。",
                                if d == self.day { "今日" } else { "昨日" }
                            )
                        } else {
                            self.set(&d, Rec::Taken(when.clone()));
                            self.awaiting = None;
                            self.arrival_due = None;
                            self.cue = None;
                            self.save();
                            match self.report_taken(&d, &when, &hhmm, t) {
                                Ok(true) => notes.push("お薬: 飲んだ記録を Discord に書いた".into()),
                                Ok(false) => {}
                                Err(e) => notes.push(format!("お薬: 飲んだ記録を Discord に書けなかった（{e}）")),
                            }
                            if d == self.day {
                                "えらい！記録しておくね。".into()
                            } else {
                                "よかった、記録しておくね。".into()
                            }
                        }
                    }
                }
            }
            Intent::NotYet => {
                if let Some(d) = morning_wait.filter(|_| !s.contains("これから")) {
                    self.set(&d, Rec::Missed);
                    self.awaiting = None;
                    self.save();
                    match self.report_missed(&d, &hhmm, t) {
                        Ok(true) => notes.push("お薬: 飲めなかった記録を Discord に書いた".into()),
                        Ok(false) => {}
                        Err(e) => notes.push(format!("お薬: 飲めなかった記録を Discord に書けなかった（{e}）")),
                    }
                    "そっか、記録しておくね。飲み忘れた分をどうするかは、お薬の説明やお医者さんの言うとおりにしてね。".into()
                } else {
                    self.awaiting = None;
                    "わかった、飲んだら教えてね。".into()
                }
            }
        };
        Some((i, text, notes))
    }

    /// 返事を待っているか（記録用）
    pub fn status(&self, t: i64) -> String {
        format!(
            "{}・{} 回言った・{}",
            self.day,
            self.tries,
            match self.rec(&self.day) {
                Some(Rec::Taken(_)) => "飲んだ",
                _ if self.waiting(t) => "答えを待っている",
                _ => "まだ",
            }
        )
    }

    /// Discord（オーナーだけの所）への報告を置く。置き場が無ければ Ok(false)
    fn report(&self, t: i64) -> Result<bool, String> {
        let body = format!(
            "{:02}:{:02} から {} 回声をかけたけど、まだ飲んだって聞いていないよ。飲んだら、ここに「飲んだ」って書いてね。",
            self.at_min() / 60,
            self.at_min() % 60,
            self.tries
        );
        self.write_report("waiting", &body, &format!("{}-{t}", self.day))
    }

    /// 声で時刻を替えた・戻したことを Discord（オーナーだけの所）に書く（聞き違いに気づけるように）。
    /// 置き場が無ければ Ok(false)
    pub fn report_change(&self, date: &str, min: Option<u32>, t: i64) -> Result<bool, String> {
        let hm = |m: u32| format!("{:02}:{:02}", m / 60, m % 60);
        let base = self.cfg.at_min;
        let ever = crate::schedule::time_on(&self.overrides, crate::schedule::DEFAULT_KEY).unwrap_or(base);
        // 日付の分の「いつもは」は、その曜日の分・ずっとの分・元の時刻の順
        let usual = crate::schedule::usual_of(&self.overrides, date).unwrap_or(base);
        let weekly = date.split(',').all(|k| crate::schedule::WEEK_KEYS.contains(&k));
        if weekly {
            let when = crate::schedule::say_key(date);
            let body = match min {
                Some(m) => format!(
                    "{when}のお薬の声かけを、声で頼まれたので {} にしたよ（いつもは {}）。違ったら「{when}のお薬いつもどおりにして」って言ってね。",
                    hm(m),
                    hm(ever)
                ),
                None => format!("{when}のお薬の声かけを、いつもどおり {} に戻したよ。", hm(ever)),
            };
            return self.write_report("done", &body, &format!("time-{}-{t}", date.replace(',', "-")));
        }
        let body = match (date == crate::schedule::DEFAULT_KEY, min) {
            (true, Some(m)) => format!(
                "これからのお薬の声かけを、声で頼まれたので毎日 {} にしたよ（元は {}）。違ったら「これからのお薬いつもどおりにして」って言ってね。",
                hm(m),
                hm(base)
            ),
            (true, None) => format!("これからのお薬の声かけを、元の {} に戻したよ。", hm(base)),
            (false, Some(m)) => format!(
                "{date} のお薬の声かけを、声で頼まれたので {} にしたよ（いつもは {}）。違ったら、その日のお薬を「いつもどおりにして」って言ってね。",
                hm(m),
                hm(usual)
            ),
            (false, None) => format!("{date} のお薬の声かけを、いつもどおり {} に戻したよ。", hm(usual)),
        };
        self.write_report("done", &body, &format!("time-{date}-{t}"))
    }

    /// 飲んだ記録を Discord（オーナーだけの所）に書く。置き場が無ければ Ok(false)
    fn report_taken(&self, day: &str, when: &str, hhmm: &str, t: i64) -> Result<bool, String> {
        let body = if when.is_empty() {
            format!("{day} のお薬を飲んだと記録したよ（{hhmm} に確認）。")
        } else {
            let at = when.trim_end_matches('に');
            format!("{day} のお薬を {at} に飲んだと記録したよ。")
        };
        self.write_report_titled("お薬の時間", "done", &body, &format!("taken-{day}-{t}"))
    }

    /// 飲めなかった記録を Discord（オーナーだけの所）に書く。置き場が無ければ Ok(false)
    fn report_missed(&self, day: &str, hhmm: &str, t: i64) -> Result<bool, String> {
        let body = format!("{day} のお薬は飲めなかったと記録したよ（{hhmm} に確認）。");
        self.write_report_titled("お薬の記録", "done", &body, &format!("missed-{day}-{t}"))
    }

    fn write_report(&self, status: &str, body: &str, tag: &str) -> Result<bool, String> {
        self.write_report_titled("お薬の時間", status, body, tag)
    }

    fn write_report_titled(
        &self,
        title: &str,
        status: &str,
        body: &str,
        tag: &str,
    ) -> Result<bool, String> {
        let Some(dir) = self.cfg.report_dir.as_ref() else {
            return Ok(false);
        };
        let v = serde_json::json!({
            "title": title,
            "status": status,
            "body": body,
            "private": true,
        });
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let name = format!("report-medicine-{tag}.json");
        let tmp = dir.join(format!("{name}.tmp"));
        write_private(&tmp, &v.to_string()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, dir.join(name)).map_err(|e| e.to_string())?;
        Ok(true)
    }
}

fn trim<T>(v: &mut Vec<T>, key: impl Fn(&T) -> &str) {
    // 日付の文字列は並べると古い順になる
    let mut days: Vec<String> = v.iter().map(|x| key(x).to_string()).collect();
    days.sort();
    days.dedup();
    if days.len() > KEEP_DAYS {
        let cut = days[days.len() - KEEP_DAYS].clone();
        v.retain(|x| key(x) >= cut.as_str());
    }
}

fn write_private(p: &std::path::Path, s: &str) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    o.mode(0o600);
    o.open(p)?.write_all(s.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2027-01-15 00:00 JST
    const D0: i64 = 1_799_938_800;
    fn at(day: i64, h: i64, m: i64) -> i64 {
        D0 + day * 86_400 + h * 3600 + m * 60
    }
    fn clock() -> crate::notice::Clock {
        crate::notice::Clock::simulated(9 * 3600, (9, 0, 0), 1)
    }
    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("dc-med-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        let _ = std::fs::remove_file(&p);
        p
    }
    fn med(cfg: MedCfg, t: i64) -> Medicine {
        Medicine::new(clock(), cfg, t).0
    }

    #[test]
    fn day_turns_at_five() {
        let m = med(MedCfg::default(), at(0, 12, 0));
        assert_eq!(m.day_of(at(0, 12, 0)), "2027-01-15");
        assert_eq!(m.day_of(at(1, 1, 0)), "2027-01-15", "夜中は前の晩");
        assert_eq!(m.day_of(at(1, 5, 0)), "2027-01-16");
        assert_eq!(parse_hhmm("20:00"), Some(1200));
        assert_eq!(parse_hhmm("24:00"), None);
    }

    #[test]
    fn reads_what_was_said() {
        use Intent::*;
        assert_eq!(intent("薬飲んだよ", false, false), Some(Took));
        assert_eq!(intent("お薬飲みました", false, false), Some(Took));
        assert_eq!(intent("薬飲んだっけ", false, false), Some(Ask));
        assert_eq!(intent("お薬飲んだ？", false, false), Some(Ask));
        assert_eq!(intent("まだ薬飲んでない", false, false), Some(NotYet));
        assert_eq!(intent("薬局に行った", false, false), None);
        assert_eq!(intent("うん", false, false), None, "待っていないときの「うん」は取らない");
        assert_eq!(intent("うん", true, true), Some(Took));
        assert_eq!(intent("うん、今日は寒いね、明日は雪かな", true, true), None);
        assert_eq!(intent("飲んだ", false, true), Some(Took), "今晩まだなら「飲んだ」だけでも");
        assert_eq!(intent("飲んだ", false, false), None);
        assert_eq!(intent("まだ", true, true), Some(NotYet));
        assert_eq!(intent("まだ", false, true), None);
        assert_eq!(intent("コーヒー飲んだら眠れなくなった話なんだけど", false, true), None);
    }

    #[test]
    fn says_three_times_then_discord() {
        let dir = tmp("report");
        let cfg = MedCfg { report_dir: Some(dir.clone()), ..MedCfg::default() };
        let mut m = med(cfg, at(0, 19, 0));
        assert!(m.tick(at(0, 19, 59)).is_empty());
        assert_eq!(m.tick(at(0, 20, 0)).len(), 1);
        assert_eq!(m.take_cue(at(0, 20, 0)).as_deref(), Some(CUES[0]));
        assert!(m.tick(at(0, 20, 10)).is_empty());
        m.tick(at(0, 20, 15));
        assert_eq!(m.take_cue(at(0, 20, 15)).as_deref(), Some(CUES[1]));
        m.tick(at(0, 20, 30));
        assert_eq!(m.take_cue(at(0, 20, 30)).as_deref(), Some(CUES[2]));
        assert!(m.tick(at(0, 20, 40)).is_empty());
        let n = m.tick(at(0, 20, 45));
        assert!(n[0].contains("Discord に書いた"), "{n:?}");
        assert!(m.tick(at(0, 21, 0)).is_empty(), "書くのは 1 回");
        assert!(!m.has_cue());
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(files.len(), 1);
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        assert_eq!(v["private"], true);
        assert_eq!(v["title"], "お薬の時間");
        // 戻ってきたら 1 分後にもう一度
        assert!(m.arrived(at(0, 21, 30)).is_some());
        assert!(m.tick(at(0, 21, 30)).is_empty());
        m.tick(at(0, 21, 31));
        assert_eq!(m.take_cue(at(0, 21, 31)).as_deref(), Some(ARRIVAL_CUE));
        // 23 時からは言わない
        assert!(m.arrived(at(0, 23, 10)).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_day_uses_its_own_time_and_tells_discord() {
        let dir = tmp("change");
        let cfg = MedCfg { report_dir: Some(dir.clone()), ..MedCfg::default() };
        let mut m = med(cfg, at(0, 14, 0));
        m.set_overrides(vec![("2027-01-16".into(), 21 * 60 + 30)]);
        // 替えていない日はいつもどおり
        assert_eq!(m.tick(at(0, 20, 0)).len(), 1);
        assert_eq!(m.take_cue(at(0, 20, 0)).as_deref(), Some(CUES[0]));
        // 替えた日は 21:30 まで言わない。昼の問いにも替えた時刻で答える
        assert_eq!(m.answer("今日薬飲んだっけ？", at(1, 13, 0)).unwrap().1, "今日はまだ聞いてないよ。お薬は21時半ごろだね。");
        assert!(m.tick(at(1, 20, 0)).is_empty());
        assert!(m.tick(at(1, 21, 29)).is_empty());
        assert_eq!(m.tick(at(1, 21, 30)).len(), 1);
        assert_eq!(m.take_cue(at(1, 21, 30)).as_deref(), Some(CUES[0]));
        // 次の日はまたいつもどおり
        assert_eq!(m.tick(at(2, 20, 0)).len(), 1);
        assert_eq!(m.report_change("2027-01-16", Some(21 * 60 + 30), at(0, 14, 0)), Ok(true));
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        assert_eq!(v["private"], true);
        assert!(v["body"].as_str().unwrap().contains("21:30 にしたよ（いつもは 20:00）"), "{v}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_weekly_time_moves_that_weekday_and_tells_discord() {
        let dir = tmp("weekly");
        let cfg = MedCfg { report_dir: Some(dir.clone()), ..MedCfg::default() };
        let mut m = med(cfg, at(0, 14, 0));
        // 2027-01-15 は金曜。月曜（18日）だけ 22:00、ほかはずっとの分の 21:00
        m.set_overrides(vec![("default".into(), 21 * 60), ("mon".into(), 22 * 60)]);
        assert_eq!(m.tick(at(0, 21, 0)).len(), 1);
        assert!(m.take_cue(at(0, 21, 0)).is_some());
        assert!(m.tick(at(3, 21, 0)).is_empty(), "月曜は曜日の分");
        assert_eq!(m.tick(at(3, 22, 0)).len(), 1);
        assert!(m.take_cue(at(3, 22, 0)).is_some());
        assert_eq!(m.tick(at(4, 21, 0)).len(), 1);
        assert_eq!(m.report_change("mon", Some(22 * 60), at(0, 14, 0)), Ok(true));
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        assert_eq!(
            v["body"],
            "毎週月曜のお薬の声かけを、声で頼まれたので 22:00 にしたよ（いつもは 21:00）。違ったら「毎週月曜のお薬いつもどおりにして」って言ってね。"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_always_time_moves_every_evening() {
        let dir = tmp("always");
        let cfg = MedCfg { report_dir: Some(dir.clone()), ..MedCfg::default() };
        let mut m = med(cfg, at(0, 14, 0));
        m.set_overrides(vec![("2027-01-16".into(), 22 * 60), ("default".into(), 21 * 60)]);
        assert!(m.tick(at(0, 20, 0)).is_empty());
        assert_eq!(m.tick(at(0, 21, 0)).len(), 1);
        assert!(m.take_cue(at(0, 21, 0)).is_some());
        assert!(m.tick(at(1, 21, 0)).is_empty(), "その日の分が先に効く");
        assert_eq!(m.tick(at(1, 22, 0)).len(), 1);
        assert!(m.take_cue(at(1, 22, 0)).is_some());
        assert_eq!(m.tick(at(2, 21, 0)).len(), 1);
        assert!(!m.taken_on("2027-01-17"));
        assert_eq!(m.report_change("default", Some(21 * 60), at(0, 14, 0)), Ok(true));
        assert_eq!(m.report_change("2027-01-18", None, at(0, 14, 1)), Ok(true));
        let mut bodies: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| {
                let v: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
                v["body"].as_str().unwrap().to_string()
            })
            .collect();
        bodies.sort();
        assert_eq!(
            bodies,
            vec![
                "2027-01-18 のお薬の声かけを、いつもどおり 21:00 に戻したよ。".to_string(),
                "これからのお薬の声かけを、声で頼まれたので毎日 21:00 にしたよ（元は 20:00）。違ったら「これからのお薬いつもどおりにして」って言ってね。".to_string(),
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn took_ends_the_night_and_is_recorded() {
        let p = tmp("state.tsv");
        let cfg = MedCfg { state: Some(p.clone()), ..MedCfg::default() };
        let mut m = med(cfg.clone(), at(0, 19, 0));
        m.tick(at(0, 20, 0));
        m.take_cue(at(0, 20, 0));
        let (i, s) = m.answer("うん", at(0, 20, 5)).unwrap();
        assert_eq!(i, Intent::Took);
        assert_eq!(s, "えらい！記録しておくね。");
        assert!(m.tick(at(0, 20, 15)).is_empty(), "もう言わない");
        assert!(m.arrived(at(0, 21, 0)).is_none());
        assert_eq!(m.answer("薬飲んだっけ", at(0, 22, 0)).unwrap().1, "今日は20:05に飲んだって聞いてるよ。");
        assert!(m.answer("薬飲んだよ", at(0, 22, 1)).unwrap().1.contains("2回飲んでないか"));
        // 次の日に起こし直しても記録は残る。昨日の分は聞いているので朝は聞かない
        let mut m2 = med(cfg, at(1, 8, 0));
        assert!(m2.arrived(at(1, 8, 0)).is_none());
        assert_eq!(m2.answer("昨日薬飲んだっけ", at(1, 8, 1)).unwrap().1, "昨日は20:05に飲んだって聞いてるよ。");
        assert_eq!(m2.answer("薬飲んだっけ", at(1, 8, 2)).unwrap().1, "今日はまだ聞いてないよ。お薬は20時ごろだね。");
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("taken\t2027-01-15\t20:05に"), "{text}");
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn taken_before_the_time_skips_the_reminder() {
        let mut m = med(MedCfg::default(), at(0, 18, 0));
        assert_eq!(m.answer("お薬飲んだよ", at(0, 19, 30)).unwrap().0, Intent::Took);
        assert!(m.tick(at(0, 20, 0)).is_empty());
        assert!(!m.has_cue());
    }

    #[test]
    fn morning_asks_about_last_night() {
        let p = tmp("morning.tsv");
        let cfg = MedCfg { state: Some(p.clone()), ..MedCfg::default() };
        let mut m = med(cfg.clone(), at(0, 19, 0));
        // 夜は一度も答えなかった
        for k in 0..4 {
            m.tick(at(0, 20, 15 * k));
            m.take_cue(at(0, 20, 15 * k));
        }
        assert!(m.arrived(at(1, 4, 50)).is_none(), "05:00 より前は聞かない");
        assert!(m.arrived(at(1, 7, 30)).is_some());
        assert_eq!(m.take_cue(at(1, 7, 31)).as_deref(), Some(MORNING_CUE));
        assert_eq!(m.answer("飲めたよ", at(1, 7, 32)).unwrap().1, "よかった、記録しておくね。");
        assert_eq!(m.answer("昨日薬飲んだっけ", at(1, 9, 0)).unwrap().1, "昨日は飲んだって聞いてるよ。");
        assert!(m.arrived(at(1, 10, 0)).is_none(), "朝に聞くのは 1 回");
        // 起こし直しても、朝に聞いたことは覚えている
        let mut m2 = med(cfg.clone(), at(2, 7, 0));
        assert!(m2.arrived(at(2, 7, 0)).is_some(), "2 日目の晩（記録なし）は聞く");
        let (_, s) = m2.answer("飲めなかった", at(2, 7, 1)).unwrap();
        assert!(s.contains("お医者さん"), "飲み足すようには言わない: {s}");
        let mut m3 = med(cfg, at(2, 8, 0));
        assert!(m3.arrived(at(2, 8, 0)).is_none());
        assert_eq!(m3.answer("昨日の薬飲んだっけ", at(2, 8, 1)).unwrap().1, "昨日は飲めなかったって聞いてるよ。");
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn first_day_does_not_ask_about_the_day_before() {
        let mut m = med(MedCfg::default(), at(1, 7, 0));
        assert!(m.arrived(at(1, 7, 0)).is_none(), "使い始める前の晩は聞かない");
    }

    #[test]
    fn morning_report_counts_for_last_night() {
        let mut m = med(MedCfg::default(), at(0, 19, 0));
        assert_eq!(m.answer("薬飲んだ", at(1, 8, 10)).unwrap().1, "よかった、記録しておくね。");
        assert_eq!(m.answer("昨日薬飲んだっけ", at(1, 8, 11)).unwrap().1, "昨日は次の日の08:10に飲んだって聞いてるよ。");
        assert_eq!(m.answer("薬飲んだ", at(1, 9, 0)).unwrap().1, "昨日の夜の分はもう聞いてるよ。今日の分は夜にね。");
        // 今晩の一言はいつもどおり
        m.tick(at(1, 20, 0));
        assert!(m.has_cue());
    }

    #[test]
    fn restart_in_the_evening_reminds_again_but_discord_once() {
        let p = tmp("restart.tsv");
        let dir = tmp("restart-report");
        let cfg = MedCfg { state: Some(p.clone()), report_dir: Some(dir.clone()), ..MedCfg::default() };
        let mut m = med(cfg.clone(), at(0, 19, 0));
        for k in 0..4 {
            m.tick(at(0, 20, 15 * k));
            m.take_cue(at(0, 20, 15 * k));
        }
        let mut m2 = med(cfg, at(0, 21, 0));
        m2.tick(at(0, 21, 0));
        assert!(m2.take_cue(at(0, 21, 0)).is_some(), "起こし直したらまた言う");
        for k in 1..4 {
            m2.tick(at(0, 21, 15 * k));
            m2.take_cue(at(0, 21, 15 * k));
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "Discord は 1 晩 1 回");
        std::fs::remove_file(&p).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recorded_taken_and_missed_are_written_to_discord_report_dir() {
        let p = tmp("rec-discord.tsv");
        let dir = tmp("rec-discord-report");
        let cfg = MedCfg {
            state: Some(p.clone()),
            report_dir: Some(dir.clone()),
            ..MedCfg::default()
        };
        let mut m = med(cfg, at(0, 19, 0));
        m.tick(at(0, 20, 0));
        m.take_cue(at(0, 20, 0));
        let (i, s, notes) = m.answer_with_notes("飲んだよ", at(0, 20, 5)).unwrap();
        assert_eq!(i, Intent::Took);
        assert_eq!(s, "えらい！記録しておくね。");
        assert!(notes.iter().any(|n| n.contains("Discord に書いた")), "{notes:?}");

        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(files.len(), 1);
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        assert_eq!(v["private"], true);
        assert_eq!(v["title"], "お薬の時間");
        assert_eq!(v["status"], "done");
        assert_eq!(v["body"], "2027-01-15 のお薬を 20:05 に飲んだと記録したよ。");

        // 同じ日に重ねて言っても Discord には二重で書かない
        let (_, dup, dup_notes) = m.answer_with_notes("薬飲んだよ", at(0, 21, 0)).unwrap();
        assert!(dup.contains("2回飲んでないか"), "{dup}");
        assert!(dup_notes.is_empty());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        // 2 日目の晩は答えず、翌朝「飲めたよ」と答えたときも Discord に残る
        assert!(m.arrived(at(2, 7, 30)).is_some());
        assert_eq!(m.take_cue(at(2, 7, 31)).as_deref(), Some(MORNING_CUE));
        let (_, s2, n2) = m.answer_with_notes("飲めたよ", at(2, 7, 32)).unwrap();
        assert_eq!(s2, "よかった、記録しておくね。");
        assert!(n2.iter().any(|n| n.contains("Discord に書いた")), "{n2:?}");

        // 3 日目の晩も答えず、翌朝「飲めなかった」と答えたときも Discord に残る
        assert!(m.arrived(at(3, 7, 0)).is_some());
        assert_eq!(m.take_cue(at(3, 7, 0)).as_deref(), Some(MORNING_CUE));
        let (_, s3, n3) = m.answer_with_notes("飲めなかった", at(3, 7, 1)).unwrap();
        assert!(s3.contains("お医者さん"), "{s3}");
        assert!(n3.iter().any(|n| n.contains("Discord に書いた")), "{n3:?}");

        files = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        assert_eq!(files.len(), 3);
        let parsed: Vec<serde_json::Value> = files
            .iter()
            .map(|f| serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap())
            .collect();
        assert!(parsed.iter().all(|v| v["private"] == true && v["status"] == "done"));
        assert!(parsed.iter().any(|v| {
            v["title"] == "お薬の時間"
                && v["body"] == "2027-01-16 のお薬を飲んだと記録したよ（07:32 に確認）。"
        }));
        assert!(parsed.iter().any(|v| {
            v["title"] == "お薬の記録"
                && v["body"] == "2027-01-17 のお薬は飲めなかったと記録したよ（07:01 に確認）。"
        }));

        std::fs::remove_file(&p).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
