pub mod config;
pub mod engine;
pub mod probe;

pub const SOURCE: &str = "apps";

pub fn event_line(f: &engine::Fire, ts: f64) -> String {
    desk_companion_bridge::event_line(SOURCE, &f.event(), desk_companion_bridge::round_ms(ts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_line_json_shape() {
        let f = engine::Fire {
            kind: "app_long",
            entity: "app.com.apple.dt.Xcode".into(),
            value: "Xcode 2時間0分".into(),
            prompt: config::DEFAULT_LONG_PROMPT.into(),
            fallback: "Xcode、もう3時間目だよ。".into(),
            priority: "low".into(),
        };
        let v: serde_json::Value =
            serde_json::from_str(event_line(&f, 1_763_150_000.123_4).trim()).unwrap();
        assert_eq!(v["source"], "apps");
        assert_eq!(v["kind"], "app_long");
        assert_eq!(v["entity"], "app.com.apple.dt.Xcode");
        assert_eq!(v["priority"], "low");
        assert_eq!(v["ts"], 1_763_150_000.123);
        assert_eq!(v.as_object().unwrap().len(), 8);
    }
}
