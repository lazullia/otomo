use desk_companion_bridge::cfg::{boolean, num, text};
use serde_json::Value;

pub const DEFAULT_SOCKET: &str = "/tmp/desk-companion-ext.sock";
pub const DEFAULT_POLL_S: f64 = 30.0;
pub const DEFAULT_LONG_AFTER_MIN: f64 = 120.0;
pub const DEFAULT_REPEAT_MIN: f64 = 60.0;
pub const DEFAULT_MAX_PER_STREAK: u32 = 3;
pub const DEFAULT_IDLE_RESET_MIN: f64 = 10.0;
pub const DEFAULT_SWITCH_GRACE_MIN: f64 = 5.0;
pub const DEFAULT_LATE: &str = "00:30-04:30";
pub const DEFAULT_LATE_AFTER_MIN: f64 = 20.0;
pub const DEFAULT_UTC_OFFSET_MIN: i64 = 540;
pub const DEFAULT_PRIORITY: &str = "low";
pub const DEFAULT_LONG_PROMPT: &str =
    "相手が同じアプリを長く続けて使っていることを、アプリ名と何時間目かだけ短く伝え、休憩を軽くすすめてください。";
pub const DEFAULT_LATE_PROMPT: &str =
    "夜中なのに相手がまだアプリを使っていることに、アプリ名だけ添えて短く気づかせてください。責めないでください。";
pub const DEFAULT_LONG_FALLBACKS: &[&str] = &[
    "{say}、もう{n}時間目だよ。目くらい休めたら？",
    "{say}、{n}時間目に入ったけど。水でも飲んできたら？",
    "まだ{say}？もう{n}時間目なんだけど。少しは立ったら？",
];
pub const DEFAULT_LATE_FALLBACK: &str = "夜中にまだ{say}{verb}の？明日つらくなっても知らないよ。";

#[derive(Debug, Clone, PartialEq)]
pub struct AppRule {
    pub bundle: Option<String>,
    pub name: Option<String>,
    pub say: String,
    pub watch: bool,
}

impl AppRule {
    pub fn matches(&self, bundle: &str, name: &str) -> bool {
        match (&self.bundle, &self.name) {
            (Some(b), _) => b == bundle,
            (None, Some(n)) => n == name,
            (None, None) => false,
        }
    }
}

fn rule(bundle: &str, say: &str, watch: bool) -> AppRule {
    AppRule {
        bundle: Some(bundle.to_string()),
        name: None,
        say: say.to_string(),
        watch,
    }
}

pub fn default_apps() -> Vec<AppRule> {
    vec![
        rule("com.apple.dt.Xcode", "Xcode", false),
        rule("com.microsoft.VSCode", "VS Code", false),
        rule("com.apple.Terminal", "ターミナル", false),
        rule("com.googlecode.iterm2", "ターミナル", false),
        rule("com.apple.QuickTimePlayerX", "動画", true),
        rule("com.colliderli.iina", "動画", true),
        rule("org.videolan.vlc", "動画", true),
        rule("com.apple.TV", "動画", true),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start_min: u32,
    pub end_min: u32,
}

impl Span {
    pub fn parse(s: &str) -> Option<Self> {
        let hm = |t: &str| {
            let (h, m) = t.trim().split_once(':')?;
            let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
            (h < 24 && m < 60).then_some(h * 60 + m)
        };
        let (a, b) = s.split_once('-')?;
        let sp = Self {
            start_min: hm(a)?,
            end_min: hm(b)?,
        };
        (sp.start_min != sp.end_min).then_some(sp)
    }

    pub fn contains(&self, min_of_day: u32) -> bool {
        let (a, b, m) = (self.start_min, self.end_min, min_of_day);
        if a < b {
            (a..b).contains(&m)
        } else {
            m >= a || m < b
        }
    }

    pub fn format(&self) -> String {
        format!(
            "{:02}:{:02}-{:02}:{:02}",
            self.start_min / 60,
            self.start_min % 60,
            self.end_min / 60,
            self.end_min % 60
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub socket: String,
    pub poll_s: f64,
    pub apps: Vec<AppRule>,
    pub others: bool,
    pub long_after_s: f64,
    pub repeat_s: f64,
    pub max_per_streak: u32,
    pub idle_reset_s: f64,
    pub switch_grace_s: f64,
    pub late: Option<Span>,
    pub late_after_s: f64,
    pub utc_offset_min: i64,
    pub priority: String,
    pub long_prompt: String,
    pub long_fallbacks: Vec<String>,
    pub late_prompt: String,
    pub late_fallback: String,
    pub clock_speed: f64,
    pub clock_start: Option<f64>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            socket: DEFAULT_SOCKET.to_string(),
            poll_s: DEFAULT_POLL_S,
            apps: default_apps(),
            others: false,
            long_after_s: DEFAULT_LONG_AFTER_MIN * 60.0,
            repeat_s: DEFAULT_REPEAT_MIN * 60.0,
            max_per_streak: DEFAULT_MAX_PER_STREAK,
            idle_reset_s: DEFAULT_IDLE_RESET_MIN * 60.0,
            switch_grace_s: DEFAULT_SWITCH_GRACE_MIN * 60.0,
            late: Span::parse(DEFAULT_LATE),
            late_after_s: DEFAULT_LATE_AFTER_MIN * 60.0,
            utc_offset_min: DEFAULT_UTC_OFFSET_MIN,
            priority: DEFAULT_PRIORITY.to_string(),
            long_prompt: DEFAULT_LONG_PROMPT.to_string(),
            long_fallbacks: DEFAULT_LONG_FALLBACKS.iter().map(|s| s.to_string()).collect(),
            late_prompt: DEFAULT_LATE_PROMPT.to_string(),
            late_fallback: DEFAULT_LATE_FALLBACK.to_string(),
            clock_speed: 1.0,
            clock_start: None,
        }
    }
}

const TOP_KEYS: &[&str] = &[
    "enabled",
    "socket",
    "poll_s",
    "apps",
    "others",
    "long_after_min",
    "repeat_min",
    "max_per_streak",
    "idle_reset_min",
    "switch_grace_min",
    "late",
    "late_after_min",
    "utc_offset_min",
    "priority",
    "long_prompt",
    "long_fallbacks",
    "late_prompt",
    "late_fallback",
    "clock",
];

const APP_KEYS: &[&str] = &["bundle", "name", "say", "watch"];
const CLOCK_KEYS: &[&str] = &["start", "speed"];

fn only(v: &Value, keys: &[&str], at: &str) -> Result<(), String> {
    let o = v
        .as_object()
        .ok_or_else(|| format!("{at}: オブジェクトで書いてください"))?;
    for k in o.keys() {
        if k.starts_with('_') || keys.contains(&k.as_str()) {
            continue;
        }
        return Err(format!("{at}: 知らない鍵 {k}"));
    }
    Ok(())
}

fn non_empty(v: &Value, k: &str) -> Result<Option<String>, String> {
    match text(v, k)? {
        None => Ok(None),
        Some(s) if s.trim().is_empty() => Err(format!("{k} は空でない文字列で書いてください")),
        Some(s) => Ok(Some(s.trim().to_string())),
    }
}

fn minutes(v: &Value, k: &str, d: f64, min: f64) -> Result<f64, String> {
    let m = num(v, k, d)?;
    if !m.is_finite() || m < min {
        return Err(format!("{k} は {min} 以上の分で書いてください"));
    }
    Ok(m * 60.0)
}

fn parse_app(v: &Value, i: usize) -> Result<AppRule, String> {
    let at = format!("apps[{i}]");
    only(v, APP_KEYS, &at)?;
    let bundle = non_empty(v, "bundle")?;
    let name = non_empty(v, "name")?;
    if bundle.is_none() && name.is_none() {
        return Err(format!("{at}: bundle か name のどちらかが要る"));
    }
    let say = non_empty(v, "say")?
        .or_else(|| name.clone())
        .ok_or_else(|| format!("{at}: bundle だけのときは say（呼び名）が要る"))?;
    Ok(AppRule {
        bundle,
        name,
        say,
        watch: boolean(v, "watch", false)?,
    })
}

pub fn parse(src: &str) -> Result<Config, String> {
    let v: Value =
        serde_json::from_str(src).map_err(|e| format!("設定の JSON が読めない: {e}"))?;
    only(&v, TOP_KEYS, "設定")?;
    let d = Config::default();

    let poll_s = num(&v, "poll_s", d.poll_s)?;
    if !poll_s.is_finite() || !(5.0..=600.0).contains(&poll_s) {
        return Err("poll_s は 5〜600 秒で書いてください".into());
    }

    let apps = match v.get("apps") {
        None | Some(Value::Null) => d.apps,
        Some(Value::Array(a)) => a
            .iter()
            .enumerate()
            .map(|(i, x)| parse_app(x, i))
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err("apps は配列で書いてください".into()),
    };

    let late = match v.get("late") {
        None => d.late,
        Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("off") => {
            None
        }
        Some(Value::String(s)) => Some(
            Span::parse(s).ok_or_else(|| "late は HH:MM-HH:MM の形で書いてください".to_string())?,
        ),
        Some(_) => return Err("late は HH:MM-HH:MM の文字列か null で書いてください".into()),
    };

    let max_per_streak = num(&v, "max_per_streak", d.max_per_streak as f64)?;
    if !max_per_streak.is_finite() || !(1.0..=24.0).contains(&max_per_streak) {
        return Err("max_per_streak は 1〜24 で書いてください".into());
    }

    let offset = num(&v, "utc_offset_min", d.utc_offset_min as f64)?;
    if !offset.is_finite() || !(-720.0..=840.0).contains(&offset) {
        return Err("utc_offset_min は -720〜840 の範囲で書いてください".into());
    }

    let priority = match non_empty(&v, "priority")? {
        None => d.priority,
        Some(p) if matches!(p.as_str(), "low" | "normal" | "high") => p,
        Some(_) => return Err("priority は low / normal / high のどれかで書いてください".into()),
    };

    let long_fallbacks = match v.get("long_fallbacks") {
        None | Some(Value::Null) => d.long_fallbacks,
        Some(Value::Array(a)) if !a.is_empty() => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::trim)
                    .filter(|s| s.contains("{say}") && s.contains("{n}"))
                    .map(str::to_string)
                    .ok_or_else(|| {
                        "long_fallbacks は {say} と {n} を含む文字列の配列で書いてください"
                            .to_string()
                    })
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err("long_fallbacks は空でない配列で書いてください".into()),
    };
    let late_fallback = non_empty(&v, "late_fallback")?.unwrap_or(d.late_fallback);
    if !late_fallback.contains("{say}") {
        return Err("late_fallback には {say} を入れてください".into());
    }

    let (clock_speed, clock_start) = match v.get("clock") {
        None | Some(Value::Null) => (1.0, None),
        Some(c) => {
            only(c, CLOCK_KEYS, "clock")?;
            let speed = num(c, "speed", 1.0)?;
            if !speed.is_finite() || speed <= 0.0 {
                return Err("clock.speed は 0 より大きい数で書いてください".into());
            }
            let start = match c.get("start") {
                None | Some(Value::Null) => None,
                Some(x) => Some(
                    x.as_f64()
                        .ok_or_else(|| "clock.start は UNIX 秒で書いてください".to_string())?,
                ),
            };
            (speed, start)
        }
    };

    Ok(Config {
        enabled: boolean(&v, "enabled", d.enabled)?,
        socket: non_empty(&v, "socket")?.unwrap_or(d.socket),
        poll_s,
        apps,
        others: boolean(&v, "others", d.others)?,
        long_after_s: minutes(&v, "long_after_min", DEFAULT_LONG_AFTER_MIN, 10.0)?,
        repeat_s: minutes(&v, "repeat_min", DEFAULT_REPEAT_MIN, 10.0)?,
        max_per_streak: max_per_streak as u32,
        idle_reset_s: minutes(&v, "idle_reset_min", DEFAULT_IDLE_RESET_MIN, 1.0)?,
        switch_grace_s: minutes(&v, "switch_grace_min", DEFAULT_SWITCH_GRACE_MIN, 0.0)?,
        late,
        late_after_s: minutes(&v, "late_after_min", DEFAULT_LATE_AFTER_MIN, 1.0)?,
        utc_offset_min: offset.round() as i64,
        priority,
        long_prompt: non_empty(&v, "long_prompt")?.unwrap_or(d.long_prompt),
        long_fallbacks,
        late_prompt: non_empty(&v, "late_prompt")?.unwrap_or(d.late_prompt),
        late_fallback,
        clock_speed,
        clock_start,
    })
}

pub fn describe(c: &Config) -> Vec<String> {
    let mins = |s: f64| (s / 60.0).round() as i64;
    let mut out = vec![
        format!("enabled: {}", c.enabled),
        format!("socket: {}", c.socket),
        format!("poll_s: {}", c.poll_s),
        format!(
            "長く使う: {} 分から、{} 分ごと、続けて {} 回まで",
            mins(c.long_after_s),
            mins(c.repeat_s),
            c.max_per_streak
        ),
        format!(
            "途切れ: 操作なし {} 分（見るアプリは除く）、ほかのアプリ {} 分",
            mins(c.idle_reset_s),
            mins(c.switch_grace_s)
        ),
        match c.late {
            Some(l) => format!("夜中: {}、{} 分続けたら一晩 1 回", l.format(), mins(c.late_after_s)),
            None => "夜中: なし".to_string(),
        },
        format!("優先度: {}", c.priority),
        format!(
            "アプリ: {} 件（見るもの {} 件）、一覧にないアプリ: {}",
            c.apps.len(),
            c.apps.iter().filter(|a| a.watch).count(),
            if c.others { "名前で数える" } else { "数えない" }
        ),
    ];
    if c.clock_start.is_some() || c.clock_speed != 1.0 {
        out.push(format!("時計: 確かめ用（{} 倍）", c.clock_speed));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_is_off_with_defaults() {
        let c = parse("{}").unwrap();
        assert_eq!(c, Config::default());
        assert!(!c.enabled);
        assert_eq!(c.long_after_s, 7200.0);
        assert_eq!(c.late.unwrap().format(), "00:30-04:30");
        assert!(c.apps.iter().any(|a| a.say == "Xcode" && !a.watch));
        assert!(c.apps.iter().any(|a| a.say == "動画" && a.watch));
        assert_eq!(c.priority, "low");
    }

    #[test]
    fn apps_and_numbers_are_read() {
        let c = parse(
            r#"{"enabled":true,"poll_s":15,"long_after_min":90,"late":"off",
                "apps":[{"name":"Blender"},{"bundle":"com.google.Chrome","say":"ブラウザ","watch":true}],
                "clock":{"start":1000,"speed":60}}"#,
        )
        .unwrap();
        assert!(c.enabled);
        assert_eq!(c.poll_s, 15.0);
        assert_eq!(c.long_after_s, 5400.0);
        assert_eq!(c.late, None);
        assert_eq!(c.apps.len(), 2);
        assert_eq!(c.apps[0].say, "Blender");
        assert!(c.apps[0].matches("org.blender", "Blender"));
        assert!(c.apps[1].matches("com.google.Chrome", "Google Chrome"));
        assert!(!c.apps[1].matches("com.apple.Safari", "ブラウザ"));
        assert_eq!(c.clock_start, Some(1000.0));
        assert_eq!(c.clock_speed, 60.0);
    }

    #[test]
    fn bad_configs_are_errors() {
        for bad in [
            r#"{"unknown":1}"#,
            r#"{"poll_s":1}"#,
            r#"{"apps":[{"bundle":"com.x"}]}"#,
            r#"{"apps":[{"say":"x"}]}"#,
            r#"{"apps":[{"name":"x","extra":1}]}"#,
            r#"{"late":"25:00-03:00"}"#,
            r#"{"late":"01:00-01:00"}"#,
            r#"{"priority":"urgent"}"#,
            r#"{"long_fallbacks":["{say}だけ"]}"#,
            r#"{"late_fallback":"夜中だよ"}"#,
            r#"{"long_after_min":5}"#,
            r#"{"clock":{"speed":0}}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn span_wraps_midnight() {
        let s = Span::parse("23:30-02:00").unwrap();
        assert!(s.contains(23 * 60 + 30));
        assert!(s.contains(60));
        assert!(!s.contains(2 * 60));
        assert!(!s.contains(12 * 60));
        let d = Span::parse("00:30-04:30").unwrap();
        assert!(d.contains(30) && d.contains(4 * 60 + 29) && !d.contains(10));
    }

    #[test]
    fn describe_has_no_app_names() {
        let lines = describe(&Config::default()).join("\n");
        assert!(!lines.contains("Xcode"));
        assert!(lines.contains("アプリ: 8 件（見るもの 4 件）"));
    }
}
