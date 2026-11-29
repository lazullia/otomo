use desk_companion_apps::engine::{Front, Sample};
use serde_json::Value;

pub const AWAY_IDLE_S: f64 = 86_400.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Playing,
    Streaming,
    Watching,
    Competing,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Online,
    Idle,
    Away,
}

fn ident(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .take(48)
        .collect::<String>()
        .to_ascii_lowercase()
}

pub fn sample(status: Status, acts: &[(Kind, &str)]) -> Sample {
    if status == Status::Away {
        return Sample { front: None, idle_s: 0.0 };
    }
    let pick = acts.iter().find(|(k, n)| *k != Kind::Other && !n.trim().is_empty());
    let front = pick.map(|(k, n)| {
        let name: String = n.trim().chars().filter(|c| !c.is_control()).take(40).collect();
        let tag = match k {
            Kind::Playing => "playing",
            Kind::Streaming => "streaming",
            Kind::Watching => "watching",
            Kind::Competing => "competing",
            Kind::Other => "other",
        };
        let id = ident(&name);
        Front {
            bundle: format!("discord.{tag}.{}", if id.is_empty() { "x".to_string() } else { id }),
            name,
            watch: *k == Kind::Watching,
        }
    });
    let idle_s = if status == Status::Idle { AWAY_IDLE_S } else { 0.0 };
    Sample { front, idle_s }
}

pub fn parse_config(v: Option<&Value>) -> Result<Option<desk_companion_apps::config::Config>, String> {
    let v = match v {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v,
    };
    let mut v = v.clone();
    let o = v.as_object_mut().ok_or("activity はオブジェクトで書く")?;
    o.entry("others").or_insert(Value::Bool(true));
    o.entry("apps").or_insert(Value::Array(Vec::new()));
    let c = desk_companion_apps::config::parse(&v.to_string()).map_err(|e| format!("activity: {e}"))?;
    Ok(c.enabled.then_some(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use desk_companion_apps::engine::Engine;

    #[test]
    fn playing_becomes_a_front_app() {
        let s = sample(Status::Online, &[(Kind::Other, "気分"), (Kind::Playing, "Elden Ring")]);
        let f = s.front.unwrap();
        assert_eq!(f.bundle, "discord.playing.eldenring");
        assert_eq!(f.name, "Elden Ring");
        assert!(!f.watch);
        assert_eq!(s.idle_s, 0.0);
    }

    #[test]
    fn watching_is_watch_and_idle_status_is_idle() {
        let s = sample(Status::Idle, &[(Kind::Watching, "YouTube")]);
        assert!(s.front.as_ref().unwrap().watch);
        assert_eq!(s.idle_s, AWAY_IDLE_S);
    }

    #[test]
    fn nothing_or_offline_is_no_front() {
        assert_eq!(sample(Status::Online, &[]).front, None);
        assert_eq!(sample(Status::Online, &[(Kind::Other, "Spotify")]).front, None);
        assert_eq!(sample(Status::Away, &[(Kind::Playing, "Elden Ring")]).front, None);
        let s = sample(Status::Online, &[(Kind::Playing, "原神")]);
        assert_eq!(s.front.unwrap().bundle, "discord.playing.x");
    }

    #[test]
    fn config_is_off_unless_enabled_and_counts_any_activity() {
        assert_eq!(parse_config(None).unwrap(), None);
        assert_eq!(parse_config(Some(&serde_json::json!({}))).unwrap(), None);
        let c = parse_config(Some(&serde_json::json!({"enabled": true}))).unwrap().unwrap();
        assert!(c.others);
        assert!(c.apps.is_empty());
        assert_eq!(c.socket, "/tmp/desk-companion-ext.sock");
        assert!(parse_config(Some(&serde_json::json!({"enabled": true, "nope": 1}))).is_err());
        assert!(parse_config(Some(&serde_json::json!(3))).is_err());
    }

    #[test]
    fn two_hours_of_a_game_gets_a_word() {
        let c = parse_config(Some(&serde_json::json!({"enabled": true, "late": null}))).unwrap().unwrap();
        let mut e = Engine::new(c);
        let s = sample(Status::Online, &[(Kind::Playing, "Elden Ring")]);
        let t0 = 1_763_175_600.0;
        let mut said = Vec::new();
        let mut t = t0;
        while t <= t0 + 7200.0 {
            said.extend(e.tick(t, &s));
            t += 30.0;
        }
        assert_eq!(said.len(), 1);
        assert_eq!(said[0].kind, "app_long");
        assert_eq!(said[0].fallback, "Elden Ring、もう3時間目だよ。目くらい休めたら？");
        assert_eq!(said[0].entity, "app.discord.playing.eldenring");
    }
}
