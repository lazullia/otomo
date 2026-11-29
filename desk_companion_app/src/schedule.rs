//! 声で決める時刻の差し替え（お薬の一言・朝のまとめ＝ラジオの一言・夜のふりかえり）
//!
//! - 日を決めて替える: 「明日のお薬を21時にして」「28日の朝のまとめを7時半にして」「金曜の夜のふりかえりを22時にして」
//!   （今日・明日・あさって・しあさって・「26日」「12月3日」・「金曜」「今週の金曜」「来週の月曜」。2 か月くらい先まで）
//! - ずっと替える: 「これからずっとお薬を21時にして」「明日から毎日…」（「明日から」なら今日の分は前の時刻のまま）
//! - 「明日のお薬いつもどおりにして」「これからのお薬いつもどおりにして」で戻す。「明日のお薬何時だっけ？」「いつものまとめ何時？」に答える
//! - 曜日ごと（「毎週月曜」）はまだ受けない（断って言い方を教える）
//!
//! 置き場は行ごとに「目当て・日付・時刻」（`medicine\t2026-11-26\t21:00`）。ずっとの分は日付の欄が `default`。
//! 日付の行が `default` より先に効く。過ぎた日の行は読むとき・書くときに落とす。
//! 「その日」はお薬と同じく 05:00 で替わる（夜中の 1 時に言った「明日」は、その日の昼から夜の分）

use std::path::PathBuf;

/// 「その日」が替わる時刻（秒）。お薬の `DAY_SHIFT_S` と同じにする（夜中の「明日」を寝て起きた日にするため）
pub const DAY_SHIFT_S: i64 = crate::medicine::DAY_SHIFT_S;
/// 朝のまとめを替えてよい時刻（分、始め・終わりの手前）。05:00 より前は「その日」の前の晩と紛れる
pub const RADIO_RANGE: (u32, u32) = (5 * 60, 24 * 60);
/// お薬を替えてよい時刻の始め（分）。朝 05:00〜12:00 は昨日の分を聞く時間なので重ねない
pub const MEDICINE_FROM: u32 = 12 * 60;
/// 夜のふりかえりを替えてよい時刻（分）。終わりは見送るまでの 90 分が日をまたがないところ
pub const EVENING_RANGE: (u32, u32) = (17 * 60, 24 * 60 - crate::evening::GIVE_UP_AFTER_MIN);
/// 日を決めて替えられるのは今日から何日先まで
pub const AHEAD_DAYS: i64 = 62;
/// ずっとの分の日付の欄
pub const DEFAULT_KEY: &str = "default";
/// 曜日ごとの分の行（0 = 月曜）
pub const WEEK_KEYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const WEEKDAYS_MASK: u8 = 0b001_1111;
const WEEKEND_MASK: u8 = 0b110_0000;
const ALL_MASK: u8 = 0b111_1111;
/// 置き場に残す行の数の上限
const KEEP: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Medicine,
    Radio,
    Evening,
}

impl Target {
    fn key(self) -> &'static str {
        match self {
            Target::Medicine => "medicine",
            Target::Radio => "radio",
            Target::Evening => "evening",
        }
    }
    fn from_key(s: &str) -> Option<Self> {
        match s {
            "medicine" => Some(Target::Medicine),
            "radio" => Some(Target::Radio),
            "evening" => Some(Target::Evening),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Target::Medicine => "お薬",
            Target::Radio => "朝のまとめ",
            Target::Evening => "夜のふりかえり",
        }
    }
    fn example(self) -> &'static str {
        match self {
            Target::Medicine => "「明日のお薬を21時にして」",
            Target::Radio => "「明日の朝のまとめを7時半にして」",
            Target::Evening => "「明日の夜のふりかえりを22時にして」",
        }
    }
    fn verb(self) -> &'static str {
        match self {
            Target::Medicine => "声をかける",
            Target::Radio => "読む",
            Target::Evening => "話す",
        }
    }
    /// 使っていないときの呼び名
    fn feature(self) -> &'static str {
        match self {
            Target::Medicine => "お薬の声かけ",
            Target::Radio => "朝のまとめ",
            Target::Evening => "夜のふりかえり",
        }
    }
    /// 今日の分がもう済んだときの文
    fn done_text(self) -> &'static str {
        match self {
            Target::Medicine => "今日のお薬は、もう飲んだって聞いてるよ。",
            Target::Radio => "今日の朝のまとめは、もう読んだよ。",
            Target::Evening => "今日の夜のふりかえりは、もう済んだよ。",
        }
    }
}

/// 「今週の金曜」「来週の金曜」「金曜」
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Week {
    /// 今日より後のいちばん近い日
    Near,
    This,
    Next,
}

/// どの日の話か
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Day {
    Tomorrow,
    Today,
    /// 今日から n 日あと（あさって 2・しあさって 3）
    After(u32),
    /// 「26日」「12月3日」
    On { month: Option<u32>, day: u32 },
    /// 「金曜」（0 = 月曜）
    Weekday { wd: u32, week: Week },
    /// 「ずっと」「毎日」「これから」。`from_tomorrow` は「明日から」
    Always { from_tomorrow: bool },
    /// 「毎週月曜」「平日」「毎週土日」。`mask` は月曜 = 1 の曜日の束（0 なら曜日が無い）
    Weekly { mask: u8 },
    /// 「来週」「週末」「3日後」など、日が一つに決まらない
    Vague,
    /// 日の言葉が無い
    Unknown,
}

/// 午前・午後の言葉
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    None,
    Am,
    Pm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Set {
        target: Target,
        day: Day,
        h: u32,
        m: u32,
        period: Period,
    },
    Reset {
        target: Target,
        day: Day,
    },
    Query {
        target: Target,
        day: Day,
    },
    /// 替えたいが時刻が聞き取れない
    NeedTime {
        target: Target,
        day: Day,
    },
    /// 二つ以上の目当てを一度に言った
    Both,
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !"、。,.!！「」『』…〜~".contains(*c))
        .map(|c| match c {
            '?' => '？',
            '：' => ':',
            '０'..='９' => char::from_u32(c as u32 - '０' as u32 + '0' as u32).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn has_any(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}

const MED_WORDS: &[&str] = &["薬", "くすり", "クスリ"];
const RADIO_WORDS: &[&str] = &["まとめ", "ラジオ", "読み上げ"];
/// ほかの目当ての言葉が無いときだけ朝のまとめと読む（「お薬の一言」「ふりかえりの一言」と紛れる）
const RADIO_WEAK_WORDS: &[&str] = &["ひとこと", "一言"];
const EVENING_WORDS: &[&str] = &["ふりかえり", "振り返り", "振りかえり", "ふり返り"];
const SET_WORDS: &[&str] = &[
    "にして",
    "に変え",
    "にかえ",
    "に変更",
    "に設定",
    "にセット",
    "にずらし",
    "に遅らせ",
    "に早め",
    "でお願い",
    "にお願い",
    "に教えて",
    "に言って",
    "に読んで",
    "に話して",
    "に声かけ",
    "に声をかけ",
    "にリマインド",
];
/// 時刻の無い「替えて」（「時間」の言葉と一緒のときだけ取る）
const CHANGE_WORDS: &[&str] = &[
    "変えて",
    "かえて",
    "変更",
    "ずらして",
    "遅らせて",
    "早めて",
    "設定して",
];
const RESET_WORDS: &[&str] = &[
    "いつもどおり",
    "いつも通り",
    "ふだんどおり",
    "普段どおり",
    "普段通り",
    "元に戻",
    "もとに戻",
    "戻して",
    "取り消",
    "とりけし",
    "キャンセル",
];
const QUERY_WORDS: &[&str] = &[
    "？",
    "っけ",
    "かな",
    "何時か",
    "何時なの",
    "何時だ",
    "何時に",
];
const ALWAYS_WORDS: &[&str] = &[
    "ずっと",
    "毎日",
    "毎晩",
    "毎朝",
    "これから",
    "今後",
    "この先",
    "今日から",
    "きょうから",
];
const FROM_TOMORROW_WORDS: &[&str] = &["明日から", "あしたから", "あすから"];
const WEEKDAYS: &str = "月火水木金土日";
const KANA_WEEKDAYS: &[&str] = &[
    "げつようび",
    "かようび",
    "すいようび",
    "もくようび",
    "きんようび",
    "どようび",
    "にちようび",
];

fn day_of_words(s: &str) -> Day {
    let from_tomorrow = has_any(s, FROM_TOMORROW_WORDS);
    let always = from_tomorrow
        || has_any(s, ALWAYS_WORDS)
        || (s.contains("いつも") && !has_any(s, &["いつもどおり", "いつも通り", "いつもの時間"]));
    let mask = weekday_mask(s);
    // 「毎週」「平日」「毎月曜」、または「ずっと」と曜日（「これからずっと月曜は」）
    let weekly = has_any(s, &["毎週", "曜日ごと", "週ごと", "平日"]) || every_weekday(s);
    if weekly || (always && mask != 0) {
        return Day::Weekly { mask };
    }
    if always {
        return Day::Always { from_tomorrow };
    }
    if let Some(d) = date_words(s) {
        return d;
    }
    if has_any(s, &["しあさって", "明々後日"]) {
        return Day::After(3);
    }
    if has_any(s, &["あさって", "明後日"]) {
        return Day::After(2);
    }
    if let Some(wd) = weekday(s) {
        let week = if s.contains("来週") {
            Week::Next
        } else if s.contains("今週") {
            Week::This
        } else {
            Week::Near
        };
        return Day::Weekday { wd, week };
    }
    if has_any(s, &["来週", "再来週", "週末", "来月"]) {
        return Day::Vague;
    }
    if has_any(s, &["今日", "きょう", "今夜", "今晩", "こんばん", "今朝"]) {
        return Day::Today;
    }
    if has_any(s, &["明日", "あした", "あす"]) {
        return Day::Tomorrow;
    }
    Day::Unknown
}

/// 「26日」「12月3日」（数字に続く日・月）。「3日後」「2日間」「11月」だけは日が決まらない
fn date_words(s: &str) -> Option<Day> {
    let cs: Vec<char> = kanji_digits(s).chars().collect();
    let num_before = |end: usize| -> Option<(u32, usize)> {
        let mut b = end;
        while b > 0 && cs[b - 1].is_ascii_digit() && end - b < 2 {
            b -= 1;
        }
        if b == end {
            return None;
        }
        let n: u32 = cs[b..end].iter().collect::<String>().parse().ok()?;
        Some((n, b))
    };
    let mut month_only = false;
    for i in 0..cs.len() {
        match cs[i] {
            '日' => {
                let Some((day, b)) = num_before(i) else {
                    continue;
                };
                if matches!(cs.get(i + 1), Some('後' | '間' | '前')) {
                    return Some(Day::Vague);
                }
                let month = (b > 0 && cs[b - 1] == '月')
                    .then(|| num_before(b - 1).map(|m| m.0))
                    .flatten();
                if day == 0 || day > 31 || month.is_some_and(|m| m == 0 || m > 12) {
                    return Some(Day::On { month: Some(0), day: 0 });
                }
                return Some(Day::On { month, day });
            }
            '月' if num_before(i).is_some() => month_only = true,
            _ => {}
        }
    }
    month_only.then_some(Day::Vague)
}

/// 言った曜日の束（月曜 = 1）。「平日」は月〜金、「土日」「週末」は土日
fn weekday_mask(s: &str) -> u8 {
    let cs: Vec<char> = s.chars().collect();
    let mut m = 0u8;
    for i in 1..cs.len() {
        if cs[i] == '曜' {
            if let Some(p) = WEEKDAYS.chars().position(|c| c == cs[i - 1]) {
                m |= 1 << p;
            }
        }
    }
    for (p, w) in KANA_WEEKDAYS.iter().enumerate() {
        if s.contains(w) {
            m |= 1 << p;
        }
    }
    if s.contains("平日") {
        m |= WEEKDAYS_MASK;
    }
    if has_any(s, &["土日", "週末"]) {
        m |= WEEKEND_MASK;
    }
    m
}

/// 「毎月曜」「毎金曜日」
fn every_weekday(s: &str) -> bool {
    let cs: Vec<char> = s.chars().collect();
    (2..cs.len()).any(|i| cs[i] == '曜' && cs[i - 2] == '毎' && WEEKDAYS.contains(cs[i - 1]))
}

/// 「毎週月曜・木曜」「平日」「毎週土日」
fn say_weekly(mask: u8) -> String {
    match mask {
        WEEKDAYS_MASK => "平日".into(),
        WEEKEND_MASK => "毎週土日".into(),
        _ => {
            let days: Vec<String> = WEEKDAYS
                .chars()
                .enumerate()
                .filter(|(i, _)| mask >> i & 1 == 1)
                .map(|(_, c)| format!("{c}曜"))
                .collect();
            format!("毎週{}", days.join("・"))
        }
    }
}

/// 置き場の日付の欄を言葉に（`default` → 「ずっと」、`mon,thu` → 「毎週月曜・木曜」、日付はそのまま）
pub fn say_key(date: &str) -> String {
    if date == DEFAULT_KEY {
        return "ずっと".into();
    }
    let mask = date
        .split(',')
        .map(|k| WEEK_KEYS.iter().position(|w| *w == k))
        .try_fold(0u8, |m, p| p.map(|p| m | 1 << p));
    match mask {
        Some(m) if m != 0 => say_weekly(m),
        _ => date.to_string(),
    }
}

/// 「金曜」「金曜日」「きんようび」（0 = 月曜）
fn weekday(s: &str) -> Option<u32> {
    let cs: Vec<char> = s.chars().collect();
    for i in 1..cs.len() {
        if cs[i] == '曜' {
            if let Some(p) = WEEKDAYS.chars().position(|c| c == cs[i - 1]) {
                return Some(p as u32);
            }
        }
    }
    KANA_WEEKDAYS
        .iter()
        .position(|w| s.contains(w))
        .map(|p| p as u32)
}

/// 漢数字の並び（「二十一」「九」「三十」）を数字に。0〜99 まで
fn kanji_digits(s: &str) -> String {
    fn val(c: char) -> Option<u32> {
        "〇一二三四五六七八九"
            .chars()
            .position(|k| k == c)
            .map(|p| p as u32)
            .or(match c {
                '零' => Some(0),
                _ => None,
            })
    }
    let mut out = String::new();
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        if val(cs[i]).is_none() && cs[i] != '十' {
            out.push(cs[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < cs.len() && (val(cs[i]).is_some() || cs[i] == '十') {
            i += 1;
        }
        let run: Vec<char> = cs[start..i].to_vec();
        let n = match run.iter().position(|&c| c == '十') {
            Some(p) => {
                let tens = if p == 0 {
                    Some(1)
                } else if p == 1 {
                    val(run[0])
                } else {
                    None
                };
                let ones = match run.len() - p - 1 {
                    0 => Some(0),
                    1 => val(run[p + 1]),
                    _ => None,
                };
                tens.zip(ones).map(|(t, o)| t * 10 + o)
            }
            None if run.len() <= 2 => run.iter().try_fold(0, |a, &c| val(c).map(|v| a * 10 + v)),
            None => None,
        };
        match n {
            Some(n) => out.push_str(&n.to_string()),
            None => out.extend(run),
        }
    }
    out
}

/// 文の中の最後の時刻（「21時」「夜9時半」「7時15分」「21:30」）。`(時, 分, 午前午後)`
fn find_time(s: &str) -> Option<(u32, u32, Period)> {
    let cs: Vec<char> = kanji_digits(s).chars().collect();
    let digits_before = |end: usize| -> Option<(u32, usize)> {
        let mut b = end;
        while b > 0 && cs[b - 1].is_ascii_digit() && end - b < 2 {
            b -= 1;
        }
        if b == end {
            return None;
        }
        cs[b..end]
            .iter()
            .collect::<String>()
            .parse()
            .ok()
            .map(|n| (n, b))
    };
    let mut found = None;
    for i in 0..cs.len() {
        let (h, m, b) = match cs[i] {
            '時' if cs.get(i + 1) != Some(&'間') => {
                let Some((h, b)) = digits_before(i) else {
                    continue;
                };
                let mut m = 0;
                if cs.get(i + 1) == Some(&'半') {
                    m = 30;
                } else {
                    let mut e = i + 1;
                    while e < cs.len() && cs[e].is_ascii_digit() && e - i <= 2 {
                        e += 1;
                    }
                    if e > i + 1 && cs.get(e) == Some(&'分') {
                        m = cs[i + 1..e].iter().collect::<String>().parse().unwrap_or(0);
                    }
                }
                (h, m, b)
            }
            ':' => {
                let Some((h, b)) = digits_before(i) else {
                    continue;
                };
                let mm: String = cs[i + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if mm.len() != 2 {
                    continue;
                }
                (h, mm.parse().unwrap_or(99), b)
            }
            _ => continue,
        };
        if h > 24 || m > 59 {
            continue;
        }
        let before: String = cs[b.saturating_sub(3)..b].iter().collect();
        // 「夜中」「深夜」は午前（「夜」より先に見る）
        let period = if has_any(&before, &["夜中", "よなか", "深夜", "夜明け"]) {
            Period::Am
        } else if has_any(&before, &["午後", "夜", "よる", "夕方", "晩", "ばん"]) {
            Period::Pm
        } else if has_any(&before, &["午前", "朝", "あさ"]) {
            Period::Am
        } else {
            Period::None
        };
        found = Some((h, m, period));
    }
    found
}

/// 聞いた文が時刻の差し替えのことか読む
pub fn parse(heard: &str) -> Option<Ask> {
    let s = norm(heard);
    let med = has_any(&s, MED_WORDS);
    let evening = has_any(&s, EVENING_WORDS);
    let radio = has_any(&s, RADIO_WORDS) || (!med && !evening && has_any(&s, RADIO_WEAK_WORDS));
    let target = match (med, radio, evening) {
        (true, false, false) => Target::Medicine,
        (false, true, false) => Target::Radio,
        (false, false, true) => Target::Evening,
        (false, false, false) => return None,
        _ => {
            return (has_any(&s, SET_WORDS) || has_any(&s, RESET_WORDS)).then_some(Ask::Both);
        }
    };
    let day = day_of_words(&s);
    if has_any(&s, RESET_WORDS) && (day != Day::Unknown || has_any(&s, &["時間", "時刻"])) {
        return Some(Ask::Reset { target, day });
    }
    let time = find_time(&s);
    if s.contains("何時") && has_any(&s, QUERY_WORDS) && day != Day::Unknown {
        return Some(Ask::Query { target, day });
    }
    if has_any(&s, SET_WORDS) {
        if let Some((h, m, period)) = time {
            return Some(Ask::Set {
                target,
                day,
                h,
                m,
                period,
            });
        }
    }
    if has_any(&s, CHANGE_WORDS) && has_any(&s, &["時間", "時刻"]) {
        return Some(match time {
            Some((h, m, period)) => Ask::Set {
                target,
                day,
                h,
                m,
                period,
            },
            None => Ask::NeedTime { target, day },
        });
    }
    None
}

/// 午前・午後の言葉と目当てから 0 時からの分に。お薬・夜のふりかえりは夜の一言なので、午前の言葉が無い 1〜11 時は午後に読む
pub fn resolve_min(target: Target, h: u32, m: u32, period: Period) -> u32 {
    let night = matches!(target, Target::Medicine | Target::Evening);
    let h = match period {
        Period::Pm if h < 12 => h + 12,
        Period::None if night && (1..12).contains(&h) => h + 12,
        Period::Am if h == 12 => 0,
        _ => h,
    };
    (h * 60 + m) % (24 * 60)
}

/// 読み上げの時刻（「21時」「7時半」「7時15分」）
pub fn say_hm(min: u32) -> String {
    match min % 60 {
        0 => format!("{}時", min / 60),
        30 => format!("{}時半", min / 60),
        m => format!("{}時{m}分", min / 60),
    }
}

/// 1970-01-01 からの日数 → `YYYY-MM-DD`
fn iso_of(days: i64) -> String {
    crate::ext::local_iso(days * crate::notice::DAY_S, 0)[..10].to_string()
}

/// 年月日 → 1970-01-01 からの日数（Howard Hinnant の days_from_civil）
fn days_of(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 0 = 月曜
fn weekday_of(days: i64) -> u32 {
    (days + 3).rem_euclid(7) as u32
}

/// 「明日（16日）」「28日（金曜）」「12月3日（水曜）」
fn say_when(days: i64, today: i64) -> String {
    let date = iso_of(days);
    let d = date[8..10].trim_start_matches('0');
    match days - today {
        0 => format!("今日（{d}日）"),
        1 => format!("明日（{d}日）"),
        2 => format!("あさって（{d}日）"),
        _ => {
            let wd = WEEKDAYS.chars().nth(weekday_of(days) as usize).unwrap_or('?');
            if date[..7] == iso_of(today)[..7] {
                format!("{d}日（{wd}曜）")
            } else {
                let m = date[5..7].trim_start_matches('0');
                format!("{m}月{d}日（{wd}曜）")
            }
        }
    }
}

/// どの分を替えるか
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    /// その日（1970-01-01 からの日数）
    Date(i64),
    /// 曜日ごと（月曜 = 1 の束）
    Weekly(u8),
    Always { from_tomorrow: bool },
}

/// 日の言葉を、今日（`today`、日数）から決める。決まらなければ言い直しを頼む文
fn resolve_day(day: Day, today: i64) -> Result<When, String> {
    const PAST: &str = "その日はもう過ぎてるよ。";
    const NO_DATE: &str = "その日にちはないみたい。もう一度言ってね。";
    let date = match day {
        Day::Always { from_tomorrow } => return Ok(When::Always { from_tomorrow }),
        Day::Today => today,
        Day::Tomorrow => today + 1,
        Day::After(n) => today + n as i64,
        Day::On { month: None, day } => {
            match (0..=AHEAD_DAYS).find(|k| iso_of(today + k)[8..10] == format!("{day:02}")) {
                Some(k) => today + k,
                None => return Err(NO_DATE.into()),
            }
        }
        Day::On {
            month: Some(m),
            day,
        } => {
            let y: i64 = iso_of(today)[..4].parse().unwrap_or(1970);
            let valid = |y: i64| {
                let n = days_of(y, m, day);
                (iso_of(n) == format!("{y:04}-{m:02}-{day:02}")).then_some(n)
            };
            match valid(y) {
                None => return Err(NO_DATE.into()),
                Some(n) if n >= today => n,
                Some(n) if today - n <= 180 => return Err(PAST.into()),
                Some(_) => match valid(y + 1) {
                    Some(n) => n,
                    None => return Err(NO_DATE.into()),
                },
            }
        }
        Day::Weekday { wd, week } => {
            let now_wd = weekday_of(today) as i64;
            match week {
                Week::Near => today + (wd as i64 - now_wd - 1).rem_euclid(7) + 1,
                Week::This if (wd as i64) < now_wd => return Err(PAST.into()),
                Week::This => today + wd as i64 - now_wd,
                Week::Next => today - now_wd + 7 + wd as i64,
            }
        }
        Day::Weekly { mask: 0 } => {
            return Err("何曜日の分か、「毎週月曜の」みたいに言ってね。".into())
        }
        Day::Weekly { mask: ALL_MASK } => return Ok(When::Always { from_tomorrow: false }),
        Day::Weekly { mask } => return Ok(When::Weekly(mask)),
        Day::Vague => return Err("何日の分か、「28日の」や「金曜の」みたいに言ってね。".into()),
        Day::Unknown => {
            return Err(
                "いつの分にする？「明日の」「これからずっと」「28日の」みたいに付けて言ってね。"
                    .into(),
            )
        }
    };
    if date - today > AHEAD_DAYS {
        return Err("ごめんね、2か月くらい先までしか決められないよ。".into());
    }
    Ok(When::Date(date))
}

/// 日付ごとの差し替えの置き場（`v1` の TSV、0600）
#[derive(Debug, Clone)]
pub struct Overrides {
    pub clock: crate::notice::Clock,
    path: Option<PathBuf>,
    /// 目当て・日付（`YYYY-MM-DD` か `default`）・分
    items: Vec<(Target, String, u32)>,
}

impl Overrides {
    /// 置き場があれば読む。記録に書く一言も返す
    pub fn new(clock: crate::notice::Clock, path: Option<PathBuf>) -> (Self, Option<String>) {
        let mut o = Self {
            clock,
            path,
            items: Vec::new(),
        };
        let note = match o.path.as_ref().map(std::fs::read_to_string) {
            None => None,
            Some(Ok(text)) => {
                o.load(&text);
                o.prune(o.clock.now());
                Some(format!("時刻の差し替え: {} 件を読んだ", o.items.len()))
            }
            Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => None,
            Some(Err(e)) => Some(format!("時刻の差し替え: 置き場が読めない（{}）", e.kind())),
        };
        (o, note)
    }

    fn load(&mut self, text: &str) {
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            // 日付か `default` の行だけ読む（知らない行は飛ばす）
            if let [t, date, hm] = f.as_slice() {
                let ok_date = *date == DEFAULT_KEY
                    || WEEK_KEYS.contains(date)
                    || (date.len() == 10 && date.as_bytes()[4] == b'-');
                if let (Some(t), true, Some(min)) = (
                    Target::from_key(t),
                    ok_date,
                    crate::medicine::parse_hhmm(hm),
                ) {
                    self.put(t, date, min);
                }
            }
        }
    }

    fn put(&mut self, t: Target, date: &str, min: u32) {
        self.remove(t, date);
        self.items.push((t, date.to_string(), min));
        // `default` は数字の日付より後に並ぶ
        self.items.sort_by(|a, b| a.1.cmp(&b.1));
    }

    fn remove(&mut self, t: Target, date: &str) -> bool {
        let n = self.items.len();
        self.items.retain(|(x, d, _)| !(*x == t && d == date));
        self.items.len() != n
    }

    /// 過ぎた日の行を落とす
    fn prune(&mut self, t: i64) {
        let today = self.day_of(t);
        self.items
            .retain(|(_, d, _)| d == DEFAULT_KEY || WEEK_KEYS.contains(&d.as_str()) || *d >= today);
        if self.items.len() > KEEP {
            self.items.drain(..self.items.len() - KEEP);
        }
    }

    fn save(&mut self) -> Result<(), String> {
        self.prune(self.clock.now());
        let Some(p) = self.path.as_ref() else {
            return Ok(());
        };
        let mut s = String::from("v1\n");
        for (t, d, m) in &self.items {
            s.push_str(&format!("{}\t{d}\t{:02}:{:02}\n", t.key(), m / 60, m % 60));
        }
        let tmp = p.with_extension("tmp");
        crate::run::open_private(&tmp, false)
            .and_then(|mut f| std::io::Write::write_all(&mut f, s.as_bytes()))
            .and_then(|_| std::fs::rename(&tmp, p))
            .map_err(|e| format!("置き場に書けなかった（{}）", e.kind()))
    }

    /// その日（05:00 で替わる）`YYYY-MM-DD`
    pub fn day_of(&self, t: i64) -> String {
        crate::ext::local_iso(t - DAY_SHIFT_S, self.clock.offset_s)[..10].to_string()
    }

    /// その日（05:00 で替わる）の 1970-01-01 からの日数
    fn day_num(&self, t: i64) -> i64 {
        (t - DAY_SHIFT_S + self.clock.offset_s).div_euclid(crate::notice::DAY_S)
    }

    /// その日の `min` 分の時刻（秒）
    fn instant(&self, days: i64, min: u32) -> i64 {
        days * crate::notice::DAY_S - self.clock.offset_s + min as i64 * 60
    }

    pub fn get(&self, t: Target, date: &str) -> Option<u32> {
        self.items
            .iter()
            .find(|(x, d, _)| *x == t && d == date)
            .map(|i| i.2)
    }

    /// ずっとの分（無ければ None）
    pub fn default_of(&self, t: Target) -> Option<u32> {
        self.get(t, DEFAULT_KEY)
    }

    /// その日（日数）のいつもの時刻: 曜日ごとの分・ずっとの分・元の時刻の順
    fn usual_on(&self, t: Target, days: i64, base: u32) -> u32 {
        self.get(t, WEEK_KEYS[weekday_of(days) as usize])
            .or(self.default_of(t))
            .unwrap_or(base)
    }

    /// 曜日ごとの分の一言（「月曜は22時、木曜は21時半」）。無ければ None
    fn weekly_text(&self, t: Target) -> Option<String> {
        let items: Vec<String> = WEEK_KEYS
            .iter()
            .enumerate()
            .filter_map(|(i, k)| {
                let m = self.get(t, k)?;
                let wd = WEEKDAYS.chars().nth(i)?;
                Some(format!("{wd}曜は{}", say_hm(m)))
            })
            .collect();
        (!items.is_empty()).then(|| items.join("、"))
    }

    /// 目当ての差し替え（日付か `default`・分）。お薬・ラジオ・夜のふりかえりに渡す
    pub fn for_target(&self, t: Target) -> Vec<(String, u32)> {
        self.items
            .iter()
            .filter(|i| i.0 == t)
            .map(|i| (i.1.clone(), i.2))
            .collect()
    }
}

impl Overrides {
    /// 前もって伝える一言。`ahead` 日あと（0 = 今日・1 = 明日）に日にちで替えてある目当てを、`targets` の順に並べる
    /// （「今日はお薬を21時にしてあるよ。」）。ずっとの分・曜日ごとの分はいつものことなので言わない。無ければ None
    pub fn heads_up(&self, targets: &[Target], ahead: i64, t: i64) -> Option<String> {
        let days = self.day_num(t) + ahead;
        let date = iso_of(days);
        let items: Vec<String> = targets
            .iter()
            .filter_map(|&x| {
                let m = self.get(x, &date)?;
                (m != self.usual_on(x, days, u32::MAX))
                    .then(|| format!("{}を{}", x.label(), say_hm(m)))
            })
            .collect();
        if items.is_empty() {
            return None;
        }
        let word = if ahead == 0 { "今日" } else { "明日" };
        Some(format!("{word}は{}にしてあるよ。", items.join("、")))
    }
}

/// 渡された差し替え（`for_target` の形）から、その日（`YYYY-MM-DD` で始まる）の時刻を引く。
/// 日付の行・曜日ごとの行・`default` の順
pub fn time_on(overrides: &[(String, u32)], date: &str) -> Option<u32> {
    overrides
        .iter()
        .find(|(d, _)| date.starts_with(d.as_str()) && d.len() == 10)
        .map(|o| o.1)
        .or_else(|| usual_of(overrides, date))
}

/// その日の日付の行を除いた時刻（曜日ごとの行・`default` の順）。お薬の知らせの「いつもは」
pub fn usual_of(overrides: &[(String, u32)], date: &str) -> Option<u32> {
    let wd = weekday_of_iso(date).map(|w| WEEK_KEYS[w as usize]);
    overrides
        .iter()
        .find(|(d, _)| Some(d.as_str()) == wd)
        .or_else(|| overrides.iter().find(|(d, _)| d == DEFAULT_KEY))
        .map(|o| o.1)
}

/// `YYYY-MM-DD…` の曜日（0 = 月曜）
fn weekday_of_iso(date: &str) -> Option<u32> {
    let y: i64 = date.get(..4)?.parse().ok()?;
    let m: u32 = date.get(5..7)?.parse().ok()?;
    let d: u32 = date.get(8..10)?.parse().ok()?;
    Some(weekday_of(days_of(y, m, d)))
}

/// 使っている目当ての、元の時刻（設定の値）・替えてよい範囲（分。始め・終わりの手前）・今日の分が済んだか
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub base: u32,
    pub range: (u32, u32),
    pub done_today: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Slots {
    pub medicine: Option<Slot>,
    pub radio: Option<Slot>,
    pub evening: Option<Slot>,
}

impl Slots {
    fn get(&self, t: Target) -> Option<Slot> {
        match t {
            Target::Medicine => self.medicine,
            Target::Radio => self.radio,
            Target::Evening => self.evening,
        }
    }
}

/// 置き場を替えた（お薬・ラジオ・夜のふりかえりに渡し直す。`min` が None なら戻した）
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub target: Target,
    /// `YYYY-MM-DD` か `default`
    pub date: String,
    pub min: Option<u32>,
    /// 替える前のいつもの時刻（日付の分ならずっとの分・元の時刻、ずっとの分なら元の時刻）
    pub usual: u32,
}

const NOT_SAVED: &str = "けど、記録に書けなかったよ。起こし直すと元に戻るかも。";

/// 頼みに答える（決めた文）。置き場を替えたら `Change` も返す
pub fn answer(store: &mut Overrides, ask: Ask, slots: Slots, t: i64) -> (String, Option<Change>) {
    let (target, day) = match ask {
        Ask::Both => {
            return (
                "いっぺんに言われると迷っちゃうから、ひとつずつ言ってね。".into(),
                None,
            )
        }
        Ask::Set { target, day, .. }
        | Ask::Reset { target, day }
        | Ask::Query { target, day }
        | Ask::NeedTime { target, day } => (target, day),
    };
    let Some(slot) = slots.get(target) else {
        return (
            format!("{}は今使っていないから、時間は変えられないよ。", target.feature()),
            None,
        );
    };
    let today = store.day_num(t);
    match resolve_day(day, today) {
        Err(text) => (text, None),
        Ok(When::Date(d)) => answer_date(store, ask, target, slot, d, today, t),
        Ok(When::Weekly(mask)) => answer_weekly(store, ask, target, slot, mask, today),
        Ok(When::Always { from_tomorrow }) => {
            answer_always(store, ask, target, slot, from_tomorrow, today, t)
        }
    }
}

fn range_text(target: Target, range: (u32, u32)) -> String {
    format!(
        "{}の時間は、{}から{}までのあいだで言ってね。",
        target.label(),
        say_hm(range.0),
        say_hm(range.1 - 1)
    )
}

fn answer_date(
    store: &mut Overrides,
    ask: Ask,
    target: Target,
    slot: Slot,
    days: i64,
    today: i64,
    t: i64,
) -> (String, Option<Change>) {
    let label = target.label();
    let usual = store.usual_on(target, days, slot.base);
    let date = iso_of(days);
    let when = say_when(days, today);
    let is_today = days == today;
    let change = |min| Change {
        target,
        date: date.clone(),
        min,
        usual,
    };
    match ask {
        Ask::Query { .. } => {
            let text = match store.get(target, &date) {
                Some(m) => format!(
                    "{when}の{label}は{}だよ。いつもは{}だね。",
                    say_hm(m),
                    say_hm(usual)
                ),
                None => format!("{when}の{label}は、いつもどおり{}だよ。", say_hm(usual)),
            };
            (text, None)
        }
        Ask::NeedTime { .. } => (
            format!(
                "{when}の{label}、何時にする？{}みたいに言ってね。",
                target.example()
            ),
            None,
        ),
        Ask::Reset { .. } => {
            if store.get(target, &date).is_none() {
                let text = format!(
                    "{when}の{label}は、もともといつもどおり{}だよ。",
                    say_hm(usual)
                );
                return (text, None);
            }
            if is_today && slot.done_today {
                return (target.done_text().into(), None);
            }
            store.remove(target, &date);
            let text = match store.save() {
                Ok(()) => format!(
                    "わかった。{when}の{label}は、いつもどおり{}に戻すね。",
                    say_hm(usual)
                ),
                Err(_) => format!("{when}の{label}はいつもどおりに戻した{NOT_SAVED}"),
            };
            (text, Some(change(None)))
        }
        Ask::Set { h, m, period, .. } => {
            let min = resolve_min(target, h, m, period);
            if min < slot.range.0 || min >= slot.range.1 {
                return (range_text(target, slot.range), None);
            }
            if is_today && slot.done_today {
                return (target.done_text().into(), None);
            }
            if is_today && store.instant(days, min) <= t {
                return (
                    format!("{}はもう過ぎてるよ。これから先の時間で言ってね。", say_hm(min)),
                    None,
                );
            }
            if min == usual {
                if store.remove(target, &date) {
                    let _ = store.save();
                }
                let text = format!("{when}の{label}は、いつもどおり{}だね。", say_hm(usual));
                return (text, Some(change(None)));
            }
            store.put(target, &date, min);
            let text = match store.save() {
                Ok(()) => format!(
                    "わかった。{when}の{label}は、{}に{}ね。",
                    say_hm(min),
                    target.verb()
                ),
                Err(_) => format!("{when}の{label}は{}にした{NOT_SAVED}", say_hm(min)),
            };
            (text, Some(change(Some(min))))
        }
        Ask::Both => unreachable!(),
    }
}

fn answer_weekly(
    store: &mut Overrides,
    ask: Ask,
    target: Target,
    slot: Slot,
    mask: u8,
    today: i64,
) -> (String, Option<Change>) {
    let label = target.label();
    let usual = store.default_of(target).unwrap_or(slot.base);
    let when = say_weekly(mask);
    let keys: Vec<&str> = (0..7)
        .filter(|i| mask >> i & 1 == 1)
        .map(|i| WEEK_KEYS[i])
        .collect();
    let change = |min| Change {
        target,
        date: keys.join(","),
        min,
        usual,
    };
    match ask {
        Ask::Query { .. } => {
            let now: Vec<Option<u32>> = keys.iter().map(|k| store.get(target, k)).collect();
            let text = if now.iter().all(|m| *m == now[0]) {
                match now[0] {
                    Some(m) => format!(
                        "{when}の{label}は{}だよ。いつもは{}だね。",
                        say_hm(m),
                        say_hm(usual)
                    ),
                    None => format!("{when}の{label}は、いつもどおり{}だよ。", say_hm(usual)),
                }
            } else {
                let items: Vec<String> = keys
                    .iter()
                    .zip(&now)
                    .map(|(k, m)| {
                        let i = WEEK_KEYS.iter().position(|w| w == k).unwrap_or(0);
                        let wd = WEEKDAYS.chars().nth(i).unwrap_or('?');
                        format!("{wd}曜は{}", say_hm(m.unwrap_or(usual)))
                    })
                    .collect();
                format!("{label}は、{}だよ。", items.join("、"))
            };
            (text, None)
        }
        Ask::NeedTime { .. } => (
            format!(
                "{when}の{label}、何時にする？{}みたいに言ってね。",
                target.example()
            ),
            None,
        ),
        Ask::Reset { .. } => {
            let removed = keys.iter().fold(false, |r, k| store.remove(target, k) | r);
            if !removed {
                let text = format!(
                    "{when}の{label}は、もともといつもどおり{}だよ。",
                    say_hm(usual)
                );
                return (text, None);
            }
            let text = match store.save() {
                Ok(()) => format!(
                    "わかった。{when}の{label}は、いつもどおり{}に戻すね。",
                    say_hm(usual)
                ),
                Err(_) => format!("{when}の{label}はいつもどおりに戻した{NOT_SAVED}"),
            };
            (text, Some(change(None)))
        }
        Ask::Set { h, m, period, .. } => {
            let min = resolve_min(target, h, m, period);
            if min < slot.range.0 || min >= slot.range.1 {
                return (range_text(target, slot.range), None);
            }
            if min == usual {
                if keys.iter().fold(false, |r, k| store.remove(target, k) | r) {
                    let _ = store.save();
                }
                let text = format!("{when}の{label}は、いつもどおり{}だね。", say_hm(usual));
                return (text, Some(change(None)));
            }
            for k in &keys {
                store.put(target, k, min);
            }
            // その曜日に日にちで決めた分（今日から先）があれば、そちらが先に効く
            let dated = store.for_target(target).iter().any(|(d, _)| {
                weekday_of_iso(d).is_some_and(|w| mask >> w & 1 == 1) && *d >= iso_of(today)
            });
            let mut text = match store.save() {
                Ok(()) => format!(
                    "わかった。{when}、{label}は{}に{}ね。",
                    say_hm(min),
                    target.verb()
                ),
                Err(_) => format!("{when}の{label}は{}にした{NOT_SAVED}", say_hm(min)),
            };
            if dated {
                text.push_str("日にちで変えた日は、そのままだよ。");
            }
            (text, Some(change(Some(min))))
        }
        Ask::Both => unreachable!(),
    }
}

fn answer_always(
    store: &mut Overrides,
    ask: Ask,
    target: Target,
    slot: Slot,
    from_tomorrow: bool,
    today: i64,
    t: i64,
) -> (String, Option<Change>) {
    let label = target.label();
    let base = slot.base;
    let cur = store.default_of(target);
    let usual = cur.unwrap_or(base);
    let change = |min| Change {
        target,
        date: DEFAULT_KEY.into(),
        min,
        usual: base,
    };
    match ask {
        Ask::Query { .. } => {
            let mut text = match cur {
                Some(m) => format!(
                    "いつもの{label}は{}だよ。元は{}だね。",
                    say_hm(m),
                    say_hm(base)
                ),
                None => format!("いつもの{label}は{}だよ。", say_hm(base)),
            };
            if let Some(w) = store.weekly_text(target) {
                text.push_str(&format!("{w}にしてあるよ。"));
            }
            (text, None)
        }
        Ask::NeedTime { .. } => (
            format!("これからの{label}、何時にする？時間も付けて言ってね。"),
            None,
        ),
        Ask::Reset { .. } => {
            if cur.is_none() {
                return (format!("{label}は、もともといつも{}だよ。", say_hm(base)), None);
            }
            store.remove(target, DEFAULT_KEY);
            let text = match store.save() {
                Ok(()) => format!(
                    "わかった。これからの{label}は、元の{}に戻すね。",
                    say_hm(base)
                ),
                Err(_) => format!("これからの{label}は元の{}に戻した{NOT_SAVED}", say_hm(base)),
            };
            (text, Some(change(None)))
        }
        Ask::Set { h, m, period, .. } => {
            let min = resolve_min(target, h, m, period);
            if min < slot.range.0 || min >= slot.range.1 {
                return (range_text(target, slot.range), None);
            }
            if min == usual {
                return (format!("{label}は、もういつも{}だよ。", say_hm(min)), None);
            }
            let today_iso = iso_of(today);
            // 「明日から」: 今日の分がまだこれからなら、今日は前の時刻のまま
            let today_usual = store.usual_on(target, today, base);
            let pin = from_tomorrow
                && store.get(target, &today_iso).is_none()
                && !slot.done_today
                && store.instant(today, today_usual) > t;
            if pin {
                store.put(target, &today_iso, today_usual);
            }
            let dated = store
                .for_target(target)
                .iter()
                .any(|(d, _)| d.len() == 10 && !(pin && *d == today_iso));
            let weekly = store.weekly_text(target).is_some();
            if min == base {
                store.remove(target, DEFAULT_KEY);
            } else {
                store.put(target, DEFAULT_KEY, min);
            }
            let how = if from_tomorrow {
                "明日から毎日"
            } else {
                "これから毎日"
            };
            let mut text = match store.save() {
                Ok(()) => format!(
                    "わかった。{how}、{label}は{}に{}ね。",
                    say_hm(min),
                    target.verb()
                ),
                Err(_) => format!("{how}の{label}は{}にした{NOT_SAVED}", say_hm(min)),
            };
            if pin {
                text.push_str(&format!("今日は{}のままだよ。", say_hm(today_usual)));
            }
            match (dated, weekly) {
                (true, true) => text.push_str("日にちや曜日で変えた分は、そのままだよ。"),
                (true, false) => text.push_str("日にちで変えた日は、そのままだよ。"),
                (false, true) => text.push_str("曜日で変えた分は、そのままだよ。"),
                (false, false) => {}
            }
            (text, Some(change((min != base).then_some(min))))
        }
        Ask::Both => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2027-01-15（金曜）00:00 JST
    const D0: i64 = 1_799_938_800;
    fn at(day: i64, h: i64, m: i64) -> i64 {
        D0 + day * 86_400 + h * 3600 + m * 60
    }
    fn clock() -> crate::notice::Clock {
        crate::notice::Clock::simulated(9 * 3600, (9, 0, 0), 1)
    }
    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dc-schedule-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("schedule.tsv")
    }
    fn slot(base: u32, range: (u32, u32)) -> Option<Slot> {
        Some(Slot {
            base,
            range,
            done_today: false,
        })
    }
    fn slots() -> Slots {
        Slots {
            medicine: slot(20 * 60, (MEDICINE_FROM, 23 * 60)),
            radio: slot(8 * 60, RADIO_RANGE),
            evening: slot(21 * 60 + 30, EVENING_RANGE),
        }
    }
    fn set(target: Target, day: Day, h: u32, m: u32, period: Period) -> Option<Ask> {
        Some(Ask::Set {
            target,
            day,
            h,
            m,
            period,
        })
    }
    fn say(s: &mut Overrides, q: &str, t: i64) -> (String, Option<Change>) {
        answer(s, parse(q).unwrap_or_else(|| panic!("{q}")), slots(), t)
    }

    #[test]
    fn epoch_and_weekday() {
        assert_eq!(iso_of(D0 / 86_400 + 1), "2027-01-15");
        assert_eq!(days_of(2027, 1, 15), D0 / 86_400 + 1);
        assert_eq!(weekday_of(days_of(2027, 1, 15)), 4, "金曜");
        assert_eq!(weekday_of(days_of(2026, 11, 26)), 3, "木曜");
    }

    #[test]
    fn reads_tomorrow_requests() {
        use Day::*;
        use Period::*;
        use Target::*;
        assert_eq!(
            parse("明日のお薬を21時にして"),
            set(Medicine, Tomorrow, 21, 0, None)
        );
        assert_eq!(
            parse("あしたの薬の時間、夜9時半にして"),
            set(Medicine, Tomorrow, 9, 30, Pm)
        );
        assert_eq!(
            parse("明日はお薬二十一時に教えて"),
            set(Medicine, Tomorrow, 21, 0, None)
        );
        assert_eq!(
            parse("明日の朝のまとめ7時15分に読んで"),
            set(Radio, Tomorrow, 7, 15, None)
        );
        assert_eq!(
            parse("明日のラジオ、9:30に変えて"),
            set(Radio, Tomorrow, 9, 30, None)
        );
        assert_eq!(
            parse("明日のまとめの読み上げ時間を十時にずらして"),
            set(Radio, Tomorrow, 10, 0, None)
        );
        assert_eq!(
            parse("明日のお薬の時間を変えて"),
            Some(Ask::NeedTime {
                target: Medicine,
                day: Tomorrow
            })
        );
        assert_eq!(
            parse("明日のお薬いつもどおりにして"),
            Some(Ask::Reset {
                target: Medicine,
                day: Tomorrow
            })
        );
        assert_eq!(
            parse("明日のまとめって何時だっけ？"),
            Some(Ask::Query {
                target: Radio,
                day: Tomorrow
            })
        );
        assert_eq!(parse("明日の薬とまとめ9時にして"), Some(Ask::Both));
        // 夜のふりかえり。「一言」はほかの目当てと一緒なら朝のまとめと読まない
        assert_eq!(
            parse("明日の夜のふりかえりを10時にして"),
            set(Evening, Tomorrow, 10, 0, None)
        );
        assert_eq!(
            parse("明日の振り返りの一言、22時に話して"),
            set(Evening, Tomorrow, 22, 0, None)
        );
        assert_eq!(
            parse("明日のお薬の一言を21時にして"),
            set(Medicine, Tomorrow, 21, 0, None)
        );
        assert_eq!(
            parse("明日の一言を7時にして"),
            set(Radio, Tomorrow, 7, 0, None)
        );
    }

    #[test]
    fn reads_day_words() {
        use Day::*;
        let day = |s: &str| match parse(s) {
            Some(Ask::Set { day, .. }) => Some(day),
            _ => Option::None,
        };
        let always = |from_tomorrow| Some(Always { from_tomorrow });
        assert_eq!(day("これからずっとお薬は21時にして"), always(false));
        assert_eq!(day("明日から毎日お薬21時にして"), always(true));
        assert_eq!(day("いつもお薬は21時にして"), always(false));
        assert_eq!(day("今日からお薬は21時にして"), always(false));
        assert_eq!(
            day("26日のお薬は21時にして"),
            Some(On {
                month: Option::None,
                day: 26
            })
        );
        assert_eq!(
            day("二十八日のお薬は21時にして"),
            Some(On {
                month: Option::None,
                day: 28
            })
        );
        assert_eq!(
            day("12月3日のお薬は21時にして"),
            Some(On {
                month: Some(12),
                day: 3
            })
        );
        assert_eq!(day("あさってのお薬21時にして"), Some(After(2)));
        assert_eq!(day("しあさってのお薬21時にして"), Some(After(3)));
        assert_eq!(
            day("金曜のお薬21時にして"),
            Some(Weekday {
                wd: 4,
                week: Week::Near
            })
        );
        assert_eq!(
            day("来週の月曜日のまとめ9時にして"),
            Some(Weekday {
                wd: 0,
                week: Week::Next
            })
        );
        assert_eq!(
            day("今週のどようびのまとめ9時にして"),
            Some(Weekday {
                wd: 5,
                week: Week::This
            })
        );
        assert_eq!(day("毎週月曜のお薬21時にして"), Some(Weekly { mask: 1 }));
        assert_eq!(day("毎週月曜と木曜のお薬21時にして"), Some(Weekly { mask: 0b1001 }));
        assert_eq!(day("毎金曜のお薬21時にして"), Some(Weekly { mask: 1 << 4 }));
        assert_eq!(day("これからずっと火曜のお薬は21時にして"), Some(Weekly { mask: 2 }));
        assert_eq!(day("平日のお薬21時にして"), Some(Weekly { mask: WEEKDAYS_MASK }));
        assert_eq!(day("毎週末のまとめ9時にして"), Some(Weekly { mask: WEEKEND_MASK }));
        assert_eq!(day("毎週のお薬21時にして"), Some(Weekly { mask: 0 }));
        assert_eq!(day("週末のお薬21時にして"), Some(Vague));
        assert_eq!(day("3日後のお薬21時にして"), Some(Vague));
        assert_eq!(day("来週のお薬21時にして"), Some(Vague));
        assert_eq!(day("今日のお薬21時にして"), Some(Today));
        assert_eq!(day("お薬21時にして"), Some(Unknown));
        assert_eq!(
            parse("これからのお薬いつもどおりにして"),
            Some(Ask::Reset {
                target: Target::Medicine,
                day: Always {
                    from_tomorrow: false
                }
            })
        );
        assert_eq!(
            parse("お薬っていつも何時だっけ"),
            Some(Ask::Query {
                target: Target::Medicine,
                day: Always {
                    from_tomorrow: false
                }
            })
        );
    }

    #[test]
    fn leaves_other_talk_alone() {
        // お薬の答え・問い（medicine.rs が受ける）・ふつうの話は取らない
        for s in [
            "薬飲んだよ",
            "薬飲んだっけ？",
            "昨日薬飲んだっけ",
            "明日9時に薬局に行くんだ",
            "明日のまとめ楽しみ",
            "2時間後に薬飲む",
            "明日のお薬の時間って大事だよね",
            "今日は21時に寝るよ",
            "今日のふりかえりよかったね",
            "金曜は21時に寝るよ",
        ] {
            assert_eq!(parse(s), None, "{s}");
        }
    }

    #[test]
    fn time_words() {
        assert_eq!(find_time("2時間後"), None);
        assert_eq!(find_time("お薬の時間を"), None);
        assert_eq!(find_time("午後8時"), Some((8, 0, Period::Pm)));
        assert_eq!(find_time("朝6時半"), Some((6, 30, Period::Am)));
        assert_eq!(find_time("２１時４５分"), None, "norm を通す前は全角のまま");
        assert_eq!(
            find_time(&norm("２１時４５分")),
            Some((21, 45, Period::None))
        );
        assert_eq!(find_time("26日の21時"), Some((21, 0, Period::None)));
        assert_eq!(kanji_digits("二十一時三十分"), "21時30分");
        assert_eq!(kanji_digits("十時"), "10時");
        assert_eq!(kanji_digits("九時"), "9時");
        assert_eq!(
            resolve_min(Target::Medicine, 9, 0, Period::None),
            21 * 60,
            "夜の一言なので 9 時は 21 時"
        );
        assert_eq!(resolve_min(Target::Evening, 10, 0, Period::None), 22 * 60);
        assert_eq!(resolve_min(Target::Radio, 9, 0, Period::None), 9 * 60);
        assert_eq!(resolve_min(Target::Radio, 7, 0, Period::Pm), 19 * 60);
        assert_eq!(resolve_min(Target::Medicine, 8, 0, Period::Am), 8 * 60);
        assert_eq!(say_hm(21 * 60), "21時");
        assert_eq!(say_hm(7 * 60 + 30), "7時半");
        assert_eq!(say_hm(7 * 60 + 5), "7時5分");
    }

    #[test]
    fn sets_tomorrow_and_keeps_it_in_the_file() {
        let p = tmp("set");
        let (mut s, note) = Overrides::new(clock(), Some(p.clone()));
        assert!(note.is_none(), "置き場がまだ無いときは黙る");
        let t = at(0, 14, 0);
        let (text, ch) = say(&mut s, "明日のお薬を21時にして", t);
        assert_eq!(text, "わかった。明日（16日）のお薬は、21時に声をかけるね。");
        assert_eq!(
            ch,
            Some(Change {
                target: Target::Medicine,
                date: "2027-01-16".into(),
                min: Some(21 * 60),
                usual: 20 * 60
            })
        );
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "v1\nmedicine\t2027-01-16\t21:00\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let (text, _) = say(&mut s, "明日のお薬何時だっけ？", t);
        assert_eq!(text, "明日（16日）のお薬は21時だよ。いつもは20時だね。");
        let (text, _) = say(&mut s, "今日のお薬何時だっけ？", t);
        assert_eq!(text, "今日（15日）のお薬は、いつもどおり20時だよ。");
        // 起こし直しても読む。過ぎた日は落とす
        let (s2, note) = Overrides::new(clock(), Some(p.clone()));
        assert_eq!(note.as_deref(), Some("時刻の差し替え: 1 件を読んだ"));
        assert_eq!(
            s2.for_target(Target::Medicine),
            vec![("2027-01-16".to_string(), 21 * 60)]
        );
        let (text, ch) = say(&mut s, "明日のお薬いつもどおりにして", t);
        assert_eq!(
            text,
            "わかった。明日（16日）のお薬は、いつもどおり20時に戻すね。"
        );
        assert_eq!(ch.unwrap().min, None);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "v1\n");
        let (text, ch) = say(&mut s, "明日のお薬いつもどおりにして", t);
        assert_eq!(text, "明日（16日）のお薬は、もともといつもどおり20時だよ。");
        assert!(ch.is_none());
    }

    #[test]
    fn sets_other_days() {
        // 15 日（金曜）の 14 時に言う
        let (mut s, _) = Overrides::new(clock(), None);
        let t = at(0, 14, 0);
        for (q, want, date) in [
            ("26日のお薬21時にして", "わかった。26日（火曜）のお薬は、21時に声をかけるね。", "2027-01-26"),
            ("あさってのお薬21時にして", "わかった。あさって（17日）のお薬は、21時に声をかけるね。", "2027-01-17"),
            ("金曜のお薬21時にして", "わかった。22日（金曜）のお薬は、21時に声をかけるね。", "2027-01-22"),
            ("今週の日曜のまとめ9時にして", "わかった。あさって（17日）の朝のまとめは、9時に読むね。", "2027-01-17"),
            ("来週の月曜のまとめ9時にして", "わかった。18日（月曜）の朝のまとめは、9時に読むね。", "2027-01-18"),
            ("2月3日の夜のふりかえり22時にして", "わかった。2月3日（水曜）の夜のふりかえりは、22時に話すね。", "2027-02-03"),
            ("今日のお薬21時にして", "わかった。今日（15日）のお薬は、21時に声をかけるね。", "2027-01-15"),
        ] {
            let (text, ch) = say(&mut s, q, t);
            assert_eq!(text, want, "{q}");
            assert_eq!(ch.unwrap().date, date, "{q}");
        }
        assert_eq!(s.get(Target::Medicine, "2027-01-26"), Some(21 * 60));
        assert_eq!(
            say(&mut s, "26日のお薬何時だっけ？", t).0,
            "26日（火曜）のお薬は21時だよ。いつもは20時だね。"
        );
        // 決められない日
        for (q, want) in [
            ("今週の木曜のお薬21時にして", "その日はもう過ぎてるよ。"),
            ("1月10日のお薬21時にして", "その日はもう過ぎてるよ。"),
            ("2月30日のお薬21時にして", "その日にちはないみたい。もう一度言ってね。"),
            ("3月30日のお薬21時にして", "ごめんね、2か月くらい先までしか決められないよ。"),
            ("毎週のお薬21時にして", "何曜日の分か、「毎週月曜の」みたいに言ってね。"),
            ("来週のお薬21時にして", "何日の分か、「28日の」や「金曜の」みたいに言ってね。"),
            ("お薬21時にして", "いつの分にする？「明日の」「これからずっと」「28日の」みたいに付けて言ってね。"),
        ] {
            let (text, ch) = say(&mut s, q, t);
            assert_eq!(text, want, "{q}");
            assert!(ch.is_none(), "{q}");
        }
    }

    #[test]
    fn today_must_still_be_ahead() {
        let (mut s, _) = Overrides::new(clock(), None);
        let (text, ch) = say(&mut s, "今日のお薬21時にして", at(0, 21, 30));
        assert_eq!(text, "21時はもう過ぎてるよ。これから先の時間で言ってね。");
        assert!(ch.is_none());
        let done = Slots {
            medicine: Some(Slot {
                done_today: true,
                ..slots().medicine.unwrap()
            }),
            ..slots()
        };
        let (text, ch) = answer(&mut s, parse("今日のお薬22時にして").unwrap(), done, at(0, 21, 0));
        assert_eq!(text, "今日のお薬は、もう飲んだって聞いてるよ。");
        assert!(ch.is_none());
    }

    #[test]
    fn always_changes_the_usual_time() {
        let p = tmp("always");
        let (mut s, _) = Overrides::new(clock(), Some(p.clone()));
        let t = at(0, 14, 0);
        let (text, ch) = say(&mut s, "これからずっとお薬は21時にして", t);
        assert_eq!(text, "わかった。これから毎日、お薬は21時に声をかけるね。");
        assert_eq!(
            ch,
            Some(Change {
                target: Target::Medicine,
                date: DEFAULT_KEY.into(),
                min: Some(21 * 60),
                usual: 20 * 60
            })
        );
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "v1\nmedicine\tdefault\t21:00\n"
        );
        assert_eq!(
            say(&mut s, "明日のお薬何時だっけ？", t).0,
            "明日（16日）のお薬は、いつもどおり21時だよ。"
        );
        assert_eq!(
            say(&mut s, "お薬っていつも何時だっけ", t).0,
            "いつものお薬は21時だよ。元は20時だね。"
        );
        assert_eq!(
            say(&mut s, "毎日のお薬を21時にして", t).0,
            "お薬は、もういつも21時だよ。"
        );
        // 日にちで替えた分は、ずっとの分より先に効き、戻すとずっとの分になる
        say(&mut s, "26日のお薬22時にして", t);
        let (text, _) = say(&mut s, "26日のお薬いつもどおりにして", t);
        assert_eq!(text, "わかった。26日（火曜）のお薬は、いつもどおり21時に戻すね。");
        say(&mut s, "26日のお薬22時にして", t);
        // 「明日から」: 今日の分はこれからなので前の時刻（21時）のまま
        let (text, _) = say(&mut s, "明日から毎日お薬22時半にして", t);
        assert_eq!(
            text,
            "わかった。明日から毎日、お薬は22時半に声をかけるね。今日は21時のままだよ。日にちで変えた日は、そのままだよ。"
        );
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "v1\nmedicine\t2027-01-15\t21:00\nmedicine\t2027-01-26\t22:00\nmedicine\tdefault\t22:30\n"
        );
        assert_eq!(
            time_on(&s.for_target(Target::Medicine), "2027-01-15"),
            Some(21 * 60)
        );
        assert_eq!(
            time_on(&s.for_target(Target::Medicine), "2027-01-16"),
            Some(22 * 60 + 30)
        );
        assert_eq!(
            time_on(&s.for_target(Target::Medicine), "2027-01-26T08:00:00"),
            Some(22 * 60)
        );
        // 起こし直しても読む
        let (s2, note) = Overrides::new(clock(), Some(p.clone()));
        assert_eq!(note.as_deref(), Some("時刻の差し替え: 3 件を読んだ"));
        assert_eq!(s2.default_of(Target::Medicine), Some(22 * 60 + 30));
        // 戻す
        let (text, ch) = say(&mut s, "これからのお薬いつもどおりにして", t);
        assert_eq!(text, "わかった。これからのお薬は、元の20時に戻すね。");
        assert_eq!(ch.unwrap().min, None);
        assert_eq!(s.default_of(Target::Medicine), None);
        assert_eq!(
            say(&mut s, "これからのお薬いつもどおりにして", t).0,
            "お薬は、もともといつも20時だよ。"
        );
        // 元の時刻と同じにしたら、ずっとの分は消す
        say(&mut s, "ずっと朝のまとめ9時にして", t);
        let (text, ch) = say(&mut s, "ずっと朝のまとめ8時にして", t);
        assert_eq!(text, "わかった。これから毎日、朝のまとめは8時に読むね。");
        assert_eq!(ch.unwrap().min, None);
        assert_eq!(s.default_of(Target::Radio), None);
    }

    #[test]
    fn weekly_changes_sit_between_dated_and_always() {
        let p = tmp("weekly");
        let (mut s, _) = Overrides::new(clock(), Some(p.clone()));
        let t = at(0, 14, 0); // 2027-01-15（金）
        let (text, ch) = say(&mut s, "毎週月曜のお薬は22時にして", t);
        assert_eq!(text, "わかった。毎週月曜、お薬は22時に声をかけるね。");
        assert_eq!(
            ch,
            Some(Change {
                target: Target::Medicine,
                date: "mon".into(),
                min: Some(22 * 60),
                usual: 20 * 60
            })
        );
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "v1\nmedicine\tmon\t22:00\n");
        // ずっとの分より曜日の分が先、日にちの分がさらに先
        say(&mut s, "これからずっとお薬は21時にして", t);
        let v = s.for_target(Target::Medicine);
        assert_eq!(time_on(&v, "2027-01-18"), Some(22 * 60), "月曜");
        assert_eq!(time_on(&v, "2027-01-19T21:00"), Some(21 * 60), "火曜");
        assert_eq!(
            say(&mut s, "18日のお薬何時だっけ？", t).0,
            "18日（月曜）のお薬は、いつもどおり22時だよ。"
        );
        say(&mut s, "18日のお薬22時半にして", t);
        let v = s.for_target(Target::Medicine);
        assert_eq!(time_on(&v, "2027-01-18"), Some(22 * 60 + 30));
        assert_eq!(usual_of(&v, "2027-01-18"), Some(22 * 60));
        assert_eq!(
            say(&mut s, "いつものお薬何時？", t).0,
            "いつものお薬は21時だよ。元は20時だね。月曜は22時にしてあるよ。"
        );
        // 曜日の分は前もって伝えない（いつものこと）。日にちの分だけ
        let all = [Target::Medicine];
        assert_eq!(
            s.heads_up(&all, 1, at(2, 14, 0)).as_deref(),
            Some("明日はお薬を22時半にしてあるよ。")
        );
        assert_eq!(s.heads_up(&all, 1, at(9, 14, 0)), None, "25日（月曜）は曜日の分だけ");
        assert_eq!(
            say(&mut s, "平日のお薬は21時半にして", t).0,
            "わかった。平日、お薬は21時半に声をかけるね。日にちで変えた日は、そのままだよ。"
        );
        assert_eq!(
            say(&mut s, "毎週月曜と土曜のお薬何時だっけ？", t).0,
            "お薬は、月曜は21時半、土曜は21時だよ。"
        );
        let (text, ch) = say(&mut s, "平日のお薬いつもどおりにして", t);
        assert_eq!(text, "わかった。平日のお薬は、いつもどおり21時に戻すね。");
        assert_eq!(ch.unwrap().date, "mon,tue,wed,thu,fri");
        assert_eq!(
            say(&mut s, "毎週水曜のお薬いつもどおりにして", t).0,
            "毎週水曜のお薬は、もともといつもどおり21時だよ。"
        );
        assert_eq!(
            say(&mut s, "毎週のお薬22時にして", t).0,
            "何曜日の分か、「毎週月曜の」みたいに言ってね。"
        );
        // 置き場を読み直しても曜日の行は残る（過ぎた日として落とさない）
        let (s2, _) = Overrides::new(clock(), Some(p.clone()));
        assert_eq!(s2.for_target(Target::Medicine), s.for_target(Target::Medicine));
        assert_eq!(say_key("mon,thu"), "毎週月曜・木曜");
        assert_eq!(say_key(DEFAULT_KEY), "ずっと");
        assert_eq!(say_key("2027-01-18"), "2027-01-18");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn heads_up_lists_only_dated_changes() {
        let (mut s, _) = Overrides::new(clock(), None);
        let t = at(0, 14, 0);
        let all = [Target::Radio, Target::Medicine, Target::Evening];
        assert_eq!(s.heads_up(&all, 0, t), None);
        say(&mut s, "ずっとお薬は21時にして", t);
        assert_eq!(s.heads_up(&all, 1, t), None, "ずっとの分は毎日なので言わない");
        say(&mut s, "明日のお薬22時にして", t);
        say(&mut s, "明日の朝のまとめ7時半にして", t);
        say(&mut s, "今日の夜のふりかえり22時にして", t);
        assert_eq!(
            s.heads_up(&all, 1, t).as_deref(),
            Some("明日は朝のまとめを7時半、お薬を22時にしてあるよ。")
        );
        assert_eq!(
            s.heads_up(&[Target::Medicine, Target::Evening], 0, t).as_deref(),
            Some("今日は夜のふりかえりを22時にしてあるよ。")
        );
        // 夜中の 1 時の「今日」は、寝る前の日（05:00 で替わる）
        assert_eq!(
            s.heads_up(&[Target::Evening], 0, at(1, 1, 0)).as_deref(),
            Some("今日は夜のふりかえりを22時にしてあるよ。")
        );
    }

    #[test]
    fn out_of_range_same_as_usual_and_feature_off() {
        let (mut s, _) = Overrides::new(clock(), None);
        let t = at(0, 14, 0);
        let (text, ch) = say(&mut s, "明日のお薬朝8時にして", t);
        assert_eq!(
            text,
            "お薬の時間は、12時から22時59分までのあいだで言ってね。"
        );
        assert!(ch.is_none());
        let (text, ch) = say(&mut s, "明日のまとめ夜中の3時にして", t);
        assert_eq!(
            text,
            "朝のまとめの時間は、5時から23時59分までのあいだで言ってね。"
        );
        assert!(ch.is_none());
        let (text, ch) = say(&mut s, "ずっと夜のふりかえりを23時にして", t);
        assert_eq!(
            text,
            "夜のふりかえりの時間は、17時から22時29分までのあいだで言ってね。"
        );
        assert!(ch.is_none());
        let (text, _) = say(&mut s, "明日のお薬20時にして", t);
        assert_eq!(text, "明日（16日）のお薬は、いつもどおり20時だね。");
        let off = Slots {
            medicine: Option::None,
            evening: Option::None,
            ..slots()
        };
        let (text, ch) = answer(&mut s, parse("明日のお薬21時にして").unwrap(), off, t);
        assert_eq!(
            text,
            "お薬の声かけは今使っていないから、時間は変えられないよ。"
        );
        assert!(ch.is_none());
        let (text, _) = answer(
            &mut s,
            parse("明日の夜のふりかえり22時にして").unwrap(),
            off,
            t,
        );
        assert_eq!(
            text,
            "夜のふりかえりは今使っていないから、時間は変えられないよ。"
        );
        let (text, ch) = say(&mut s, "明日の朝のまとめ7時半にして", t);
        assert_eq!(
            text,
            "わかった。明日（16日）の朝のまとめは、7時半に読むね。"
        );
        assert_eq!(ch.unwrap().min, Some(7 * 60 + 30));
        assert_eq!(
            say(&mut s, "明日の薬とまとめ9時にして", t).0,
            "いっぺんに言われると迷っちゃうから、ひとつずつ言ってね。"
        );
    }

    #[test]
    fn tomorrow_after_midnight_is_the_day_after_sleep() {
        // 夜中の 1 時に言った「明日」は、寝て起きたその日（05:00 で替わる）
        let (mut s, _) = Overrides::new(clock(), None);
        let (text, ch) = say(&mut s, "明日の朝のまとめ7時半にして", at(1, 1, 0));
        assert_eq!(
            text,
            "わかった。明日（16日）の朝のまとめは、7時半に読むね。"
        );
        assert_eq!(ch.unwrap().date, "2027-01-16");
    }

    #[test]
    fn skips_unknown_and_past_lines() {
        let p = tmp("load");
        std::fs::write(
            &p,
            "v1\nmedicine\t2020-01-14\t21:00\nmedicine\tdefault\t21:00\nradio\t2027-01-17\t07:30\nweekly\tmon\t21:00\nbroken\n",
        )
        .unwrap();
        let (s, note) = Overrides::new(clock(), Some(p));
        assert_eq!(note.as_deref(), Some("時刻の差し替え: 2 件を読んだ"));
        assert_eq!(
            s.for_target(Target::Medicine),
            vec![(DEFAULT_KEY.to_string(), 21 * 60)],
            "過ぎた日・知らない行は読まない"
        );
        assert_eq!(s.get(Target::Radio, "2027-01-17"), Some(7 * 60 + 30));
    }
}
