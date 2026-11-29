use super::*;
use crate::wake::normalize;

pub const DAYS: &[(&str, Option<i64>)] = &[
    ("", None),
    ("ルナの", None),
    ("君の", None),
    ("きみの", None),
    ("最近の", None),
    ("昨日の", Some(1)),
    ("きのうの", Some(1)),
    ("昨日分の", Some(1)),
    ("おとといの", Some(2)),
    ("一昨日の", Some(2)),
];
pub const BODY: &[&str] = &[
    "日記読んで",
    "日記を読んで",
    "日記よんで",
    "日記をよんで",
    "にっき読んで",
    "にっきよんで",
    "日記聞かせて",
    "日記を聞かせて",
    "日記きかせて",
    "日記読み上げて",
    "日記を読み上げて",
];
pub const SUFFIX: &[&str] = &["", "ください", "くれる", "くれない", "ほしい", "よ", "みて"];

pub const NONE_YET: &str = "日記はまだ一冊も書いてないよ。夜のうちに会話を読み直してから書くんだから、まずは話してくれないとね。";

pub fn request(text: &str) -> Option<Option<i64>> {
    let n = normalize(text);
    if n.is_empty() {
        return None;
    }
    for (day, ago) in DAYS {
        for b in BODY {
            for s in SUFFIX {
                if normalize(&format!("{day}{b}{s}")) == n {
                    return Some(*ago);
                }
            }
        }
    }
    None
}

pub fn label(today: i64, day: i64) -> String {
    match today - day {
        0 => "今日".into(),
        1 => "昨日".into(),
        2 => "おととい".into(),
        _ => {
            let (_, m, d) = date::ymd_of_day(day);
            format!("{m}月{d}日")
        }
    }
}

pub fn speech(md: &str) -> String {
    let lines: Vec<&str> = md.lines().collect();
    let start = if lines.first().is_some_and(|l| l.trim() == "---") {
        lines
            .iter()
            .skip(1)
            .position(|l| l.trim() == "---")
            .map_or(0, |e| e + 2)
    } else {
        0
    };
    let mut out = Vec::new();
    for l in &lines[start..] {
        let t = l.trim();
        if t.starts_with("## ") {
            break;
        }
        if t.is_empty() || t.starts_with('#') || t.starts_with('>') {
            continue;
        }
        if t.starts_with("[[") && t.ends_with("]]") {
            continue;
        }
        out.push(sanitize(&dream::unlink(t)));
    }
    clip(&out.join(""), dream::DIARY_CHARS)
}

pub fn lead(label: &str, body: &str) -> String {
    format!("{label}の日記？しかたないな、読んであげる。{body}")
}

pub fn missing(label: &str) -> String {
    format!("{label}の日記は無いよ。その日はあんまり話さなかったんじゃない？")
}

impl Memory {
    pub fn set_diary_voice(&mut self, on: bool, notes: &mut Vec<String>) {
        self.diary_voice = on;
        if !on {
            return;
        }
        if self.dream.is_some() {
            notes.push("記憶（--memory-diary-voice）: 「日記読んで」「昨日の日記読んで」と言われたら、保管庫の日記を決めた言い方で読み上げる（LLM には渡さない）".into());
        } else {
            notes.push("記憶: --memory-diary-voice は --memory-dream があるときだけ働く。日記は読まない".into());
        }
    }

    pub fn diary_voice(&self) -> bool {
        self.diary_voice && self.enabled && self.dream.is_some()
    }

    pub fn diary_say(&self, heard: &str) -> Option<(String, String)> {
        if !self.diary_voice() {
            return None;
        }
        let ago = request(heard)?;
        let (_, v) = self.dream.as_ref()?;
        let today = day_number(&self.today)?;
        let pick = match ago {
            Some(n) => {
                let (y, m, d) = date::ymd_of_day(today - n);
                let date = format!("{y:04}-{m:02}-{d:02}");
                if !v.has_diary(&date) {
                    return Some((missing(&label(today, today - n)), format!("日記: {date} は無い")));
                }
                date
            }
            None => match page::diary_dates(v)
                .into_iter()
                .find(|d| day_number(d).is_some_and(|x| x <= today))
            {
                Some(d) => d,
                None => return Some((NONE_YET.to_string(), "日記: まだ無い".into())),
            },
        };
        let day = day_number(&pick)?;
        let body = speech(&v.read(&format!("{}/{pick}.md", dream::DIARY_DIR)));
        if body.is_empty() {
            return Some((missing(&label(today, day)), format!("日記: {pick} は空")));
        }
        let n = body.chars().count();
        Some((lead(&label(today, day), &body), format!("日記: {pick} を読む（{n} 字）")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_match_only_whole_phrase() {
        assert_eq!(request("日記読んで"), Some(None));
        assert_eq!(request("日記を読んでください。"), Some(None));
        assert_eq!(request("ルナの日記、聞かせて！"), Some(None));
        assert_eq!(request("昨日の日記読んでくれる？"), Some(Some(1)));
        assert_eq!(request("おとといの日記を読んで"), Some(Some(2)));
        for t in ["", "日記", "日記って何", "日記読んでたら眠くなった", "明日の日記読んで"] {
            assert_eq!(request(t), None, "{t}");
        }
    }

    #[test]
    fn speech_takes_only_the_diary_paragraph() {
        let ex = dream::Extract {
            diary: "雨の中を歩いて帰ってきたって。[[猫のミケ]]の話もした。".into(),
            summary: "雨の話。".into(),
            facts: vec!["猫を飼っている".into()],
            open: vec!["歯医者の予約".into()],
            closed: vec![],
        };
        let md = dream::diary_md("2026-11-27", &ex, 4);
        let s = speech(&md);
        assert_eq!(s, "雨の中を歩いて帰ってきたって。猫のミケの話もした。");
        assert!(!s.contains("歯医者") && !s.contains("2026"));
        assert_eq!(label(100, 99), "昨日");
        assert_eq!(label(100, 100), "今日");
        let d = day_number("2026-11-20").unwrap();
        assert_eq!(label(d + 5, d), "11月20日");
    }
}
