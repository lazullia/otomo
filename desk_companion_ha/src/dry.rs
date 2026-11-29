//! r56: `ha-bridge --dry-run` の中身。HA にはつながない・トークンを読まない・本体へ送らない。
//!
//! - 設定を起動と同じ読み方（`config::parse`）で読み、ルールの数・種類・見る entity の数を出す
//! - `--replay FILE` があれば、模擬 HA の台本（`ha_mock/script-*.json` と同じ形:
//!   `{"initial":{entity: state}, "steps":[{"at":秒,"entity","state"}], "linger":秒}`）を、本番と同じ `Engine` に
//!   通して「いつ・どのルールが・何の種類を出すか」を数える。`garbage`・`disconnect`・`fragment` の段は接続の試験用なので数えて飛ばす
//! - 時刻は `clock`（無ければ今）から。台本の 1 秒は時計の `speed` 秒。本番の見回り（確かめ用の時計なら 20 ms）と同じ刻みで tick する
//! - 朝の一言の `state_file` は読みも書きもしない（dry-run で「今日は済み」を残さない）
//! - 出すのはルール名・種類・値（数や on/off）だけ。url・token_file のパス・prompt・fallback は出さない
use crate::config::Config;
use crate::rules::{Engine, Rule, RuleKind};
use serde_json::Value;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Replay {
    /// (台本の秒, ルール名, kind, value)
    pub fires: Vec<(f64, String, &'static str, String)>,
    pub steps: usize,
    pub skipped: usize,
    /// どのルールも見ていない entity の段
    pub unwatched: usize,
}

/// 設定の要約（接続先・トークンは出さない）。
pub fn describe(cfg: &Config) -> Vec<String> {
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    let mut ents: Vec<&str> = Vec::new();
    for r in &cfg.rules {
        let k = kind_name(&r.kind);
        match kinds.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1 += 1,
            None => kinds.push((k, 1)),
        }
        ents.push(&r.entity);
        if let RuleKind::Seat {
            morning: Some(m), ..
        } = &r.kind
        {
            ents.extend(m.temp_entity.as_deref());
            ents.extend(m.co2_entity.as_deref());
        }
    }
    ents.sort_unstable();
    ents.dedup();
    let k = kinds
        .iter()
        .map(|(k, n)| format!("{k} {n}"))
        .collect::<Vec<_>>()
        .join("、");
    vec![
        format!(
            "有効なルール: {} 個（{}）",
            cfg.rules.len(),
            if k.is_empty() { "なし".into() } else { k }
        ),
        format!("見る entity: {} 個", ents.len()),
        format!(
            "接続先・トークン: 出さない（つないでいない。トークン（{}）は読んでいない）",
            if cfg.token_file.is_some() {
                "token_file"
            } else {
                "HA_TOKEN"
            }
        ),
        format!("時計: {} 倍", cfg.clock_speed),
    ]
}

fn kind_name(k: &RuleKind) -> &'static str {
    match k {
        RuleKind::Seat { .. } => "seat",
        RuleKind::TempLow { .. } => "temp_low",
        RuleKind::Threshold { kind, .. } => kind,
        RuleKind::PressureChange { .. } => "pressure_change",
        RuleKind::Dark { .. } => "dark",
    }
}

/// dry-run 用のルール（朝の状態ファイルを外す）。
fn detach(mut r: Rule) -> Rule {
    if let RuleKind::Seat {
        morning: Some(m), ..
    } = &mut r.kind
    {
        m.state_file = None;
    }
    r
}

/// 台本を通す。`start` は時計の始まり（unix 秒）。
pub fn replay(cfg: &Config, script: &str, start: f64) -> Result<Replay, String> {
    let v: Value =
        serde_json::from_str(script).map_err(|e| format!("台本の JSON が読めない: {e}"))?;
    let mut steps: Vec<(f64, String, String)> = Vec::new();
    let mut out = Replay::default();
    for s in v
        .get("steps")
        .and_then(|s| s.as_array())
        .ok_or("台本に steps（並び）が要る")?
    {
        let at = s
            .get("at")
            .and_then(|x| x.as_f64())
            .ok_or("steps の各段に at（秒）が要る")?;
        match (
            s.get("entity").and_then(|x| x.as_str()),
            s.get("state").and_then(|x| x.as_str()),
        ) {
            (Some(e), Some(st)) => steps.push((at, e.into(), st.into())),
            _ => out.skipped += 1,
        }
    }
    steps.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.steps = steps.len();
    let linger = v.get("linger").and_then(|x| x.as_f64()).unwrap_or(1.0);
    let end = steps.last().map(|s| s.0).unwrap_or(0.0) + linger.max(0.0);
    let speed = cfg.clock_speed;
    let clock = |at: f64| start + at * speed;
    let mut engines: Vec<Engine> = cfg
        .rules
        .iter()
        .cloned()
        .map(detach)
        .map(Engine::new)
        .collect();
    let push = |at: f64, f: crate::rules::Fire, out: &mut Replay| {
        out.fires.push((at, f.rule, f.kind, f.value));
    };
    if let Some(init) = v.get("initial").and_then(|x| x.as_object()) {
        for (e, st) in init {
            let Some(st) = st.as_str() else { continue };
            for g in engines.iter_mut().filter(|g| g.watches(e)) {
                if let Some(f) = g.prime(e, st, clock(0.0)) {
                    push(0.0, f, &mut out);
                }
            }
        }
    }
    // 本番の見回りの刻み（確かめ用の時計 20 ms、実時間 200 ms）
    let dt = if speed > 1.0 { 0.02 } else { 0.2 };
    let mut i = 0;
    let mut k = 0u64;
    loop {
        let at = k as f64 * dt;
        if at > end {
            break;
        }
        for g in engines.iter_mut() {
            if let Some(f) = g.tick(clock(at)) {
                push(at, f, &mut out);
            }
        }
        while i < steps.len() && steps[i].0 <= at {
            let (sat, e, st) = &steps[i];
            let mut watched = false;
            for g in engines.iter_mut().filter(|g| g.watches(e)) {
                watched = true;
                if let Some(f) = g.update_entity(e, st, clock(*sat)) {
                    push(*sat, f, &mut out);
                }
            }
            if !watched {
                out.unwatched += 1;
            }
            i += 1;
        }
        k += 1;
    }
    Ok(out)
}

/// 標準出力に出す行。
pub fn render(r: &Replay) -> Vec<String> {
    let mut o: Vec<String> = r
        .fires
        .iter()
        .map(|(at, rule, kind, value)| format!("+{at:.2}s\t{rule}\t{kind}\t{value}"))
        .collect();
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for f in &r.fires {
        match kinds.iter_mut().find(|x| x.0 == f.2) {
            Some(x) => x.1 += 1,
            None => kinds.push((f.2, 1)),
        }
    }
    o.push(format!(
        "台本: 段 {}（どのルールも見ない entity {}、接続の試験の段は飛ばした {}）。出すはず: 計 {}（{}）。送っていない",
        r.steps,
        r.unwatched,
        r.skipped,
        r.fires.len(),
        kinds
            .iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join("、")
    ));
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    fn root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    #[test]
    fn replays_r36_script_like_the_mock() {
        let c = std::fs::read_to_string(root().join("ha_mock/bridge-test.json")).unwrap();
        let cfg = config::parse(&c).unwrap();
        let s = std::fs::read_to_string(root().join("ha_mock/script-bridge.json")).unwrap();
        let r = replay(&cfg, &s, 1_793_900_000.0).unwrap();
        let got: Vec<(&str, &str)> = r.fires.iter().map(|f| (f.2, f.3.as_str())).collect();
        // test_integration.py の want と同じ並び
        assert_eq!(
            got,
            vec![
                ("seat", "on"),
                ("temp_low", "17.5"),
                ("temp_low", "17.8"),
                ("seat", "on")
            ],
            "{r:?}"
        );
        assert_eq!(r.skipped, 2, "garbage と disconnect");
        let all = render(&r).join("\n");
        assert!(all.contains("送っていない"));
        assert!(!all.contains("おかえり"), "fallback は出さない");
    }

    #[test]
    fn describe_hides_url_and_morning_state_file_is_untouched() {
        let d = std::env::temp_dir().join(format!("ha-dry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let sf = d.join("morning-state");
        let cfg = config::parse(&format!(
            r#"{{"url":"ws://ha-private-dummy.example.invalid:8123/api/websocket","socket":"/tmp/x.sock","token_file":"/nonexistent/tok",
              "utc_offset_min":540,
              "rules":[{{"name":"seat","type":"seat","entity":"binary_sensor.s","debounce_s":1,"prompt":"p","fallback":"f",
                "morning":{{"enabled":true,"window":"04:00-11:00","state_file":"{}","temp_entity":"sensor.t"}}}}]}}"#,
            sf.display()
        ))
        .unwrap();
        let all = describe(&cfg).join("\n");
        assert!(all.contains("有効なルール: 1 個（seat 1）"), "{all}");
        assert!(all.contains("見る entity: 2 個"), "{all}");
        assert!(!all.contains("private-dummy") && !all.contains("/nonexistent"));
        // 2026-11-06 07:00 JST、座って 1 秒: morning を出すが状態ファイルは作らない
        let r = replay(
            &cfg,
            r#"{"initial":{"binary_sensor.s":"off"},"steps":[{"at":1,"entity":"binary_sensor.s","state":"on"}],"linger":2}"#,
            1_793_916_000.0,
        )
        .unwrap();
        assert_eq!(r.fires.len(), 1, "{r:?}");
        assert_eq!(r.fires[0].2, "morning");
        assert!(!sf.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
