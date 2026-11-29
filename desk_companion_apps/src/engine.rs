use crate::config::{AppRule, Config};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Front {
    pub bundle: String,
    pub name: String,
    pub watch: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub front: Option<Front>,
    pub idle_s: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fire {
    pub kind: &'static str,
    pub entity: String,
    pub value: String,
    pub prompt: String,
    pub fallback: String,
    pub priority: String,
}

impl Fire {
    pub fn event(&self) -> desk_companion_bridge::Event<'_> {
        desk_companion_bridge::Event {
            kind: self.kind,
            entity: &self.entity,
            value: &self.value,
            prompt: &self.prompt,
            fallback: &self.fallback,
            priority: &self.priority,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Streak {
    used_s: f64,
    last_seen: f64,
    said: u32,
    late_night: Option<i64>,
}

pub const AWAY_BUNDLES: &[&str] = &["com.apple.loginwindow", "com.apple.ScreenSaver.Engine"];

pub struct Engine {
    cfg: Config,
    streaks: HashMap<String, Streak>,
    last_t: Option<f64>,
}

fn ident(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .take(76)
        .collect()
}

fn hm(s: f64) -> String {
    let m = (s / 60.0).floor() as i64;
    format!("{}時間{}分", m / 60, m % 60)
}

impl Engine {
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg,
            streaks: HashMap::new(),
            last_t: None,
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn rule_for(&self, f: &Front) -> Option<AppRule> {
        if AWAY_BUNDLES.contains(&f.bundle.as_str()) {
            return None;
        }
        if let Some(r) = self.cfg.apps.iter().find(|r| r.matches(&f.bundle, &f.name)) {
            return Some(r.clone());
        }
        (self.cfg.others && !f.name.trim().is_empty()).then(|| AppRule {
            bundle: Some(f.bundle.clone()),
            name: None,
            say: f.name.trim().to_string(),
            watch: f.watch,
        })
    }

    fn local_min(&self, now: f64) -> (i64, u32) {
        let sec = now.floor() as i64 + self.cfg.utc_offset_min * 60;
        let night = (sec - 12 * 3600).div_euclid(86_400);
        (night, (sec.rem_euclid(86_400) / 60) as u32)
    }

    pub fn tick(&mut self, now: f64, s: &Sample) -> Vec<Fire> {
        let dt = match self.last_t {
            Some(t) if now > t => (now - t).min(self.cfg.poll_s * 2.0),
            _ => 0.0,
        };
        self.last_t = Some(now);

        let current = s
            .front
            .as_ref()
            .and_then(|f| self.rule_for(f).map(|r| (key_of(f, &r), f.bundle.clone(), r)));

        let grace = self.cfg.switch_grace_s;
        let cur_key = current.as_ref().map(|c| c.0.clone());
        self.streaks
            .retain(|k, st| Some(k) == cur_key.as_ref() || now - st.last_seen <= grace);

        let Some((key, bundle, rule)) = current else {
            return Vec::new();
        };
        if !rule.watch && s.idle_s >= self.cfg.idle_reset_s {
            self.streaks.remove(&key);
            return Vec::new();
        }
        let (night, min_of_day) = self.local_min(now);
        let in_late = self.cfg.late.is_some_and(|l| l.contains(min_of_day));
        let cfg = &self.cfg;
        let st = self.streaks.entry(key).or_insert_with(|| Streak {
            last_seen: now,
            ..Streak::default()
        });
        st.used_s += dt;
        st.last_seen = now;

        let entity = format!("app.{}", ident(&bundle));
        let verb = if rule.watch { "見てる" } else { "やってる" };

        let late_due = in_late && st.used_s >= cfg.late_after_s && st.late_night != Some(night);
        let next_long = cfg.long_after_s + st.said as f64 * cfg.repeat_s;
        let long_due = st.said < cfg.max_per_streak && st.used_s >= next_long;

        if late_due {
            st.late_night = Some(night);
            if long_due {
                st.said += 1;
            }
            return vec![Fire {
                kind: "app_late",
                entity,
                value: format!("{} 夜中{}時{}分", rule.say, min_of_day / 60, min_of_day % 60),
                prompt: cfg.late_prompt.clone(),
                fallback: cfg
                    .late_fallback
                    .replace("{say}", &rule.say)
                    .replace("{verb}", verb),
                priority: cfg.priority.clone(),
            }];
        }
        if long_due {
            let n = (st.used_s / 3600.0).floor() as u32 + 1;
            let tpl = &cfg.long_fallbacks[st.said as usize % cfg.long_fallbacks.len()];
            st.said += 1;
            return vec![Fire {
                kind: "app_long",
                entity,
                value: format!("{} {}（{}時間目）", rule.say, hm(st.used_s), n),
                prompt: cfg.long_prompt.clone(),
                fallback: tpl.replace("{say}", &rule.say).replace("{n}", &n.to_string()),
                priority: cfg.priority.clone(),
            }];
        }
        Vec::new()
    }
}

fn key_of(f: &Front, r: &AppRule) -> String {
    match (&r.bundle, &r.name) {
        (Some(b), _) => b.clone(),
        (None, Some(n)) => format!("name:{n}"),
        (None, None) => f.bundle.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{parse, Span};

    const NOON_JST: f64 = 1_763_175_600.0;

    fn front(bundle: &str, name: &str) -> Sample {
        Sample {
            front: Some(Front {
                bundle: bundle.into(),
                name: name.into(),
                watch: false,
            }),
            idle_s: 0.0,
        }
    }

    fn xcode() -> Sample {
        front("com.apple.dt.Xcode", "Xcode")
    }

    fn run(e: &mut Engine, t0: f64, secs: f64, s: &Sample) -> Vec<(f64, Fire)> {
        let step = e.config().poll_s;
        let mut out = Vec::new();
        let mut t = t0;
        while t <= t0 + secs {
            for f in e.tick(t, s) {
                out.push((t - t0, f));
            }
            t += step;
        }
        out
    }

    #[test]
    fn noon_is_not_late() {
        let e = Engine::new(Config::default());
        assert_eq!(e.local_min(NOON_JST).1, 12 * 60);
    }

    #[test]
    fn long_use_fires_at_two_hours_as_third_hour_then_each_hour_up_to_cap() {
        let mut e = Engine::new(Config::default());
        let fires = run(&mut e, NOON_JST, 6.0 * 3600.0, &xcode());
        let at: Vec<i64> = fires.iter().map(|(t, _)| (*t / 60.0) as i64).collect();
        assert_eq!(at, vec![120, 180, 240]);
        let f = &fires[0].1;
        assert_eq!(f.kind, "app_long");
        assert_eq!(f.entity, "app.com.apple.dt.Xcode");
        assert_eq!(f.value, "Xcode 2時間0分（3時間目）");
        assert_eq!(f.fallback, "Xcode、もう3時間目だよ。目くらい休めたら？");
        assert_eq!(f.priority, "low");
        assert!(fires[1].1.fallback.contains("4時間目"));
        assert!(fires[2].1.fallback.starts_with("まだXcode？もう5時間目"));
    }

    #[test]
    fn idle_breaks_the_streak_for_work_apps() {
        let mut e = Engine::new(Config::default());
        assert!(run(&mut e, NOON_JST, 100.0 * 60.0, &xcode()).is_empty());
        let mut idle = xcode();
        idle.idle_s = 11.0 * 60.0;
        e.tick(NOON_JST + 101.0 * 60.0, &idle);
        let fires = run(&mut e, NOON_JST + 102.0 * 60.0, 100.0 * 60.0, &xcode());
        assert!(fires.is_empty());
    }

    #[test]
    fn idle_does_not_break_watching() {
        let mut e = Engine::new(Config::default());
        let mut v = front("com.colliderli.iina", "IINA");
        v.idle_s = 3600.0;
        let fires = run(&mut e, NOON_JST, 2.0 * 3600.0, &v);
        assert_eq!(fires.len(), 1);
        assert_eq!(fires[0].1.fallback, "動画、もう3時間目だよ。目くらい休めたら？");
    }

    #[test]
    fn short_switch_keeps_streak_but_long_switch_resets() {
        let mut e = Engine::new(Config::default());
        let other = front("com.apple.finder", "Finder");
        run(&mut e, NOON_JST, 90.0 * 60.0, &xcode());
        run(&mut e, NOON_JST + 5430.0, 3.0 * 60.0, &other);
        let fires = run(&mut e, NOON_JST + 5640.0, 40.0 * 60.0, &xcode());
        assert_eq!(fires.len(), 1);

        let mut e = Engine::new(Config::default());
        run(&mut e, NOON_JST, 90.0 * 60.0, &xcode());
        run(&mut e, NOON_JST + 5430.0, 10.0 * 60.0, &other);
        let fires = run(&mut e, NOON_JST + 6060.0, 40.0 * 60.0, &xcode());
        assert!(fires.is_empty());
    }

    #[test]
    fn sleep_gap_is_not_counted() {
        let mut e = Engine::new(Config::default());
        e.tick(NOON_JST, &xcode());
        e.tick(NOON_JST + 3.0 * 3600.0, &xcode());
        assert!(e.tick(NOON_JST + 3.0 * 3600.0 + 30.0, &xcode()).is_empty());
    }

    #[test]
    fn unlisted_and_locked_screen_are_not_counted() {
        let mut e = Engine::new(Config::default());
        assert!(run(&mut e, NOON_JST, 4.0 * 3600.0, &front("com.example.secret", "Secret")).is_empty());
        let mut e = Engine::new(Config::default());
        assert!(run(&mut e, NOON_JST, 4.0 * 3600.0, &front("com.apple.loginwindow", "loginwindow")).is_empty());
        let mut e = Engine::new(Config::default());
        assert!(run(&mut e, NOON_JST, 4.0 * 3600.0, &Sample { front: None, idle_s: 0.0 }).is_empty());
    }

    #[test]
    fn others_uses_display_name() {
        let mut e = Engine::new(parse(r#"{"others":true}"#).unwrap());
        let fires = run(&mut e, NOON_JST, 2.0 * 3600.0, &front("org.blenderfoundation.blender", "Blender"));
        assert_eq!(fires.len(), 1);
        assert_eq!(fires[0].1.entity, "app.org.blenderfoundation.blender");
        assert!(fires[0].1.fallback.starts_with("Blender、"));
    }

    #[test]
    fn others_keep_the_watch_hint() {
        let mut e = Engine::new(parse(r#"{"others":true}"#).unwrap());
        let mut s = front("discord.watching.youtube", "YouTube");
        s.front.as_mut().unwrap().watch = true;
        s.idle_s = 3600.0;
        let fires = run(&mut e, NOON_JST + 13.0 * 3600.0, 30.0 * 60.0, &s);
        assert_eq!(fires.len(), 1);
        assert_eq!(fires[0].1.fallback, "夜中にまだYouTube見てるの？明日つらくなっても知らないよ。");
    }

    #[test]
    fn late_night_video_fires_once_per_night() {
        let mut e = Engine::new(Config::default());
        let one_am = NOON_JST + 13.0 * 3600.0;
        let v = front("com.apple.TV", "TV");
        let fires = run(&mut e, one_am, 2.5 * 3600.0, &v);
        let kinds: Vec<&str> = fires.iter().map(|(_, f)| f.kind).collect();
        assert_eq!(kinds, vec!["app_late", "app_long"]);
        assert_eq!(fires[0].0, 20.0 * 60.0);
        assert_eq!(
            fires[0].1.fallback,
            "夜中にまだ動画見てるの？明日つらくなっても知らないよ。"
        );
        assert_eq!(fires[0].1.value, "動画 夜中1時20分");
    }

    #[test]
    fn late_night_work_app_uses_yatteru() {
        let mut e = Engine::new(Config::default());
        let fires = run(&mut e, NOON_JST + 13.0 * 3600.0, 30.0 * 60.0, &xcode());
        assert_eq!(fires.len(), 1);
        assert_eq!(
            fires[0].1.fallback,
            "夜中にまだXcodeやってるの？明日つらくなっても知らないよ。"
        );
    }

    #[test]
    fn late_off_means_only_long() {
        let mut e = Engine::new(Config {
            late: None,
            ..Config::default()
        });
        let fires = run(&mut e, NOON_JST + 13.0 * 3600.0, 2.0 * 3600.0, &xcode());
        assert_eq!(fires.len(), 1);
        assert_eq!(fires[0].1.kind, "app_long");
    }

    #[test]
    fn long_and_late_on_same_tick_send_one() {
        let mut e = Engine::new(Config {
            late: Span::parse("14:00-15:00"),
            late_after_s: 60.0,
            ..Config::default()
        });
        let fires = run(&mut e, NOON_JST, 3.0 * 3600.0, &xcode());
        let kinds: Vec<&str> = fires.iter().map(|(_, f)| f.kind).collect();
        assert_eq!(kinds, vec!["app_late", "app_long"]);
        assert_eq!(fires[0].0, 2.0 * 3600.0);
        assert_eq!(fires[1].0, 3.0 * 3600.0);
    }
}
