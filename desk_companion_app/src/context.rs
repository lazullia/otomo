//! r84: 今日の日付・曜日・時刻と、オーナーのいる場所を、返事の頼みに添える（オーナーの話 2026-11-08
//! 「今日が何日かと、私がいる場所とかの情報は持っててもいいのかな」）。
//!
//! - 聞いた文に日付・時刻・天気・場所の言葉があるときだけ、利用者の発話の頭に 1 行で添える（記憶の塊と同じ場所）。
//!   毎回添えると、聞かれていない日付を言い出すため
//! - 場所はオーナーが設定に書いた言葉だけ（`--place`・`$T/context.conf` の `place = …`）。推し量らない・外に問い合わせない
//! - 時刻は Mac の時計と時差（`notice::local_offset_s`）

/// 添える条件の言葉（聞いた文にどれかがあれば添える）
const WORDS: &[&str] = &[
    "今日",
    "きょう",
    "明日",
    "あした",
    "あす",
    "昨日",
    "きのう",
    "明後日",
    "あさって",
    "一昨日",
    "おととい",
    "何日",
    "なんにち",
    "何月",
    "なんがつ",
    "何曜",
    "なんよう",
    "曜日",
    "日付",
    "何時",
    "なんじ",
    "時間",
    "いま何",
    "今何",
    "今週",
    "来週",
    "先週",
    "週末",
    "今月",
    "来月",
    "先月",
    "今年",
    "来年",
    "去年",
    "季節",
    "朝",
    "夜",
    "夕方",
    "お昼",
    "天気",
    "気温",
    "暑",
    "寒",
    "雨",
    "雪",
    "晴れ",
    "どこ",
    "場所",
    "近く",
    "近所",
    "この辺",
    "ここ",
    "地元",
    "住んで",
];

const WEEK: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Context {
    /// オーナーのいる場所（設定に書いた言葉。無ければ添えない）
    pub place: Option<String>,
    /// 地域の時差（秒）
    pub offset_s: i64,
    /// 条件の言葉が無くても毎回添える（確かめ用。既定は切る）
    pub always: bool,
}

impl Context {
    pub fn new(place: Option<String>) -> Self {
        Self {
            place: place.filter(|p| !p.trim().is_empty()),
            offset_s: crate::notice::local_offset_s().unwrap_or(9 * 3600),
            always: false,
        }
    }

    /// 設定ファイル（`place = …`・`always = on`。`#` から後は注）を読んで上書きする。読めない行の知らせを返す
    pub fn apply_file_text(&mut self, text: &str) -> Vec<String> {
        let mut notes = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            match line
                .split_once('=')
                .map(|(k, v)| (k.trim(), v.trim().trim_matches('"')))
            {
                Some(("place", v)) => self.place = Some(v.to_string()).filter(|p| !p.is_empty()),
                Some(("always", v)) => self.always = matches!(v, "on" | "true" | "1" | "yes"),
                _ => notes.push(format!("{} 行目を読めない", n + 1)),
            }
        }
        notes
    }

    /// 聞いた文に添える条件の言葉があるか
    pub fn wanted(&self, heard: &str) -> bool {
        self.always || WORDS.iter().any(|w| heard.contains(w))
    }

    /// その時点の（年, 月, 日, 曜日）
    fn ymdw(&self, unix_s: i64) -> (String, u32, u32, &'static str) {
        let date = crate::memory::date_of(unix_s, self.offset_s);
        let days = crate::memory::day_number(&date).unwrap_or(0);
        // 1970-01-01 は木曜日
        let wd = WEEK[((days + 4).rem_euclid(7)) as usize];
        let p: Vec<&str> = date.split('-').collect();
        (
            p.first().copied().unwrap_or("").to_string(),
            p.get(1).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0),
            p.get(2).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0),
            wd,
        )
    }

    /// 添える 1 行（UNIX 秒の時点で）。例「（いまは 2026年11月8日 日曜日 20時55分。場所は東京都。明日は11月9日 月曜日。聞かれたときだけ使う）」
    /// r100: 明日の日付と曜日も書く（日曜の夜に「あしたは日曜日だから」と言った。2026-11-08 23:37）
    pub fn line(&self, unix_s: i64) -> String {
        let (y, m, d, wd) = self.ymdw(unix_s);
        let (_, m2, d2, wd2) = self.ymdw(unix_s + 86_400);
        let s = (unix_s + self.offset_s).rem_euclid(86_400);
        let (hh, mm) = (s / 3600, s % 3600 / 60);
        let place = self
            .place
            .as_deref()
            .map(|p| format!("場所は{p}。"))
            .unwrap_or_default();
        format!(
            "（いまは {y}年{m}月{d}日 {wd}曜日 {hh}時{mm}分。{place}明日は{m2}月{d2}日 {wd2}曜日。聞かれたときだけ使う）\n"
        )
    }

    /// 聞いた文に添える 1 行（条件の言葉が無ければ None）
    pub fn block_for(&self, heard: &str, unix_s: i64) -> Option<String> {
        self.wanted(heard).then(|| self.line(unix_s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(place: Option<&str>) -> Context {
        Context {
            place: place.map(|s| s.to_string()),
            offset_s: 9 * 3600,
            always: false,
        }
    }

    // 2026-11-08 20:55 JST = 2026-11-08 11:55 UTC
    const T: i64 = 1_794_138_900;

    #[test]
    fn line_has_date_weekday_time_and_place() {
        assert_eq!(
            ctx(Some("東京都")).line(T),
            "（いまは 2026年11月8日 日曜日 20時55分。場所は東京都。明日は11月9日 月曜日。聞かれたときだけ使う）\n"
        );
        assert_eq!(
            ctx(None).line(T),
            "（いまは 2026年11月8日 日曜日 20時55分。明日は11月9日 月曜日。聞かれたときだけ使う）\n"
        );
        // 月末・年末をまたぐ
        assert!(ctx(None)
            .line(T + 53 * 86_400)
            .contains("12月31日 木曜日 20時55分。明日は1月1日 金曜日。"));
        // 日付が変わる（JST の 0 時）
        assert!(ctx(None)
            .line(T + 3 * 3600 + 5 * 60)
            .contains("11月9日 月曜日 0時0分"));
    }

    #[test]
    fn only_when_asked() {
        let c = ctx(Some("東京都"));
        for h in [
            "今日って何日だっけ",
            "明日の天気はどうかな",
            "いま何時",
            "この辺で美味しいお店ある？",
            "ちょっと寒いね",
        ] {
            assert!(c.block_for(h, T).is_some(), "{h}");
        }
        for h in ["ありがとう", "好きな食べ物は？", "おやすみ"] {
            assert!(c.block_for(h, T).is_none(), "{h}");
        }
        let a = Context {
            always: true,
            ..c.clone()
        };
        assert!(a.block_for("ありがとう", T).is_some());
    }

    #[test]
    fn config_file() {
        let mut c = Context::default();
        let notes = c.apply_file_text("# 場所\nplace = 神奈川県横浜市\nalways = off\nbad\n");
        assert_eq!(c.place.as_deref(), Some("神奈川県横浜市"));
        assert!(!c.always);
        assert_eq!(notes.len(), 1);
    }
}
