//! r36: ha-bridge の設定（JSON）。リポジトリには例（`ha-bridge.example.json`）だけを置き、トークンは書かない。
//!
//! 形式に JSON を選んだ理由: 本体がすでに使っている `serde_json` だけで読め（新しい crate が増えない）、
//! 入れ子（ルールの並び）を自作の小さな形式より間違いなく書けるため。知らない鍵は誤記の見落としを防ぐために、
//! 起動時（`parse`）はエラーにする。`_` で始まる鍵（`_comment` など）は説明用で、読まず警告もしない。
//! `ha-bridge --check-config` は同じ読み方のあと、知らない鍵を警告（終了 0）、型と範囲の誤りをエラー（終了 2）にする。
//! 起動の既定と、知らない鍵を起動時に拒むことは変えない。
use crate::rules::{Morning, Return, Rule, RuleKind, Say, Sit};
use desk_companion_bridge::cfg::{num, text};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// `ws://host:8123/api/websocket`
    pub url: String,
    /// トークンを読むファイル（リポジトリの外。権限 0600 でなければ警告）。無ければ環境変数 `HA_TOKEN`
    pub token_file: Option<String>,
    /// 本体の `--ext-events` の Unix ソケット
    pub socket: String,
    /// 再接続の待ち（秒）の最初と上限（指数で伸ばす）
    pub backoff_min_s: f64,
    pub backoff_max_s: f64,
    /// ping を送る間隔（秒）。これの 3 倍、何も届かなければ切ってつなぎ直す
    pub ping_s: f64,
    pub rules: Vec<Rule>,
    /// r37: 確かめ用の時計（`clock.speed` 倍で進む。`clock.start_unix` から始める）。既定は実時間
    pub clock_speed: f64,
    pub clock_start: Option<f64>,
}

fn token_key(k: &str) -> bool {
    k.contains("token") && k != "token_file"
}

fn only(v: &Value, keys: &[&str], at: &str) -> Result<(), String> {
    if let Some(o) = v.as_object() {
        for k in o.keys() {
            if token_key(k) {
                return Err(format!(
                    "{at}: トークンは設定ファイルに書かないでください（HA_TOKEN か token_file）"
                ));
            }
            // `_comment` のように `_` で始まる鍵は説明。中身は見ない（未知キーの警告にもしない）
            if k.starts_with('_') || keys.contains(&k.as_str()) {
                continue;
            }
            return Err(format!("{at}: 知らない鍵 {k}"));
        }
        Ok(())
    } else {
        Err(format!("{at}: オブジェクトで書いてください"))
    }
}

pub fn parse(src: &str) -> Result<Config, String> {
    let v: Value = serde_json::from_str(src).map_err(|e| format!("設定の JSON が読めない: {e}"))?;
    only(&v, TOP_KEYS, "設定")?;
    let url = text(&v, "url")?.ok_or("url が要る")?;
    crate::ws::parse_url(&url)?;
    let socket = text(&v, "socket")?.ok_or("socket が要る（本体の --ext-events と同じパス）")?;
    let mut rules = Vec::new();
    for (i, r) in v
        .get("rules")
        .and_then(|r| r.as_array())
        .ok_or("rules（並び）が要る")?
        .iter()
        .enumerate()
    {
        let at = format!("rules[{i}]");
        only(r, RULE_KEYS, &at)?;
        let ty = text(r, "type")?.ok_or(format!(
            "{at}: type が要る（seat・temp_low・temp_high・co2・humidity_low・pressure_change・dark）"
        ))?;
        // r37: 新しい種類は enabled: true のときだけ（既定は無効）。r36 の seat・temp_low は書かなければ有効のまま
        let legacy = matches!(ty.as_str(), "seat" | "temp_low");
        if !flag(r, "enabled", legacy)? {
            continue;
        }
        let d = defaults(&ty);
        let kind = match ty.as_str() {
            "seat" => RuleKind::Seat {
                debounce_s: num(r, "debounce_s", 2.5)?,
                min_interval_s: num(r, "min_interval_s", 1800.0)?,
                min_away_s: num(r, "min_away_s", 0.0)?,
                ret: sub(r, "return", &at)?
                    .map(|o| -> Result<Return, String> {
                        Ok(Return {
                            after_s: num(o, "after_s", 600.0)?,
                            phone_entity: text(o, "phone_entity")?,
                            phone_out_s: num(o, "phone_out_s", 600.0)?,
                            say: say(o, "return")?,
                        })
                    })
                    .transpose()?,
                morning: sub(r, "morning", &at)?
                    .map(|o| -> Result<Morning, String> {
                        let w = text(o, "window")?.unwrap_or_else(|| "04:00-11:00".into());
                        let (a, b) =
                            span(&w).ok_or(format!("{at}.morning: window は 07:00-11:00 の形"))?;
                        Ok(Morning {
                            start_min: a,
                            end_min: b,
                            offset_s: (num(&v, "utc_offset_min", 540.0)? * 60.0) as i64,
                            temp_entity: text(o, "temp_entity")?,
                            co2_entity: text(o, "co2_entity")?,
                            state_file: text(o, "state_file")?,
                            min_away_s: num(o, "min_away_s", 7200.0)?,
                            unknown_away_ok: flag(o, "unknown_away_ok", true)?,
                            say: say(o, "morning")?,
                        })
                    })
                    .transpose()?
                    .map(Box::new),
                sit: sub(r, "sitting_long", &at)?
                    .map(|o| -> Result<Sit, String> {
                        Ok(Sit {
                            after_s: num(o, "after_s", 5400.0)?,
                            repeat_s: num(o, "repeat_s", 5400.0)?,
                            away_debounce_s: num(o, "away_debounce_s", 120.0)?,
                            say: say(o, "sitting_long")?,
                        })
                    })
                    .transpose()?,
                dark: text(r, "dark_entity")?
                    .map(|e| -> Result<_, String> {
                        Ok((
                            e,
                            match r.get("dark_lux_below") {
                                None | Some(Value::Null) => None,
                                Some(_) => Some(num(r, "dark_lux_below", 0.0)?),
                            },
                        ))
                    })
                    .transpose()?,
            },
            "temp_low" => RuleKind::TempLow {
                below: num(r, "below", 18.0)?,
                rearm_margin: num(r, "rearm_margin", 1.0)?,
                cooldown_s: num(r, "cooldown_s", 1800.0)?,
            },
            // r152: 暑さ（既定は無効。enabled: true のときだけ）
            "temp_high" => RuleKind::Threshold {
                kind: "temp_high",
                above: true,
                at: num(r, "above", 28.0)?,
                rearm_margin: num(r, "rearm_margin", 1.0)?,
                cooldown_s: num(r, "cooldown_s", 3600.0)?,
            },
            "co2" => RuleKind::Threshold {
                kind: "co2",
                above: true,
                at: num(r, "above", 1000.0)?,
                rearm_margin: num(r, "rearm_margin", 100.0)?,
                cooldown_s: num(r, "cooldown_s", 1800.0)?,
            },
            "humidity_low" => RuleKind::Threshold {
                kind: "humidity_low",
                above: false,
                at: num(r, "below", 30.0)?,
                rearm_margin: num(r, "rearm_margin", 5.0)?,
                cooldown_s: num(r, "cooldown_s", 3600.0)?,
            },
            "pressure_change" => RuleKind::PressureChange {
                window_s: num(r, "window_s", 10800.0)?,
                delta: num(r, "delta", 4.0)?,
                cooldown_s: num(r, "cooldown_s", 10800.0)?,
            },
            "dark" => RuleKind::Dark {
                lux_below: match r.get("lux_below") {
                    None | Some(Value::Null) => None,
                    Some(_) => Some(num(r, "lux_below", 0.0)?),
                },
            },
            t => return Err(format!("{at}: 知らない type {t}")),
        };
        let priority = text(r, "priority")?.unwrap_or_else(|| d.2.into());
        if !["high", "normal", "low"].contains(&priority.as_str()) {
            return Err(format!("{at}: priority は high / normal / low"));
        }
        let or = |x: Option<String>, dv: &str, what: &str| -> Result<String, String> {
            match x {
                Some(x) => Ok(x),
                None if !dv.is_empty() => Ok(dv.to_string()),
                None => Err(format!("{at}: {what}")),
            }
        };
        rules.push(Rule {
            name: text(r, "name")?.unwrap_or_else(|| format!("{ty}{i}")),
            entity: text(r, "entity")?.ok_or(format!("{at}: entity が要る"))?,
            kind,
            prompt: or(text(r, "prompt")?, d.0, "prompt（LLM への短い指示）が要る")?,
            fallback: or(text(r, "fallback")?, d.1, "fallback（決めた言い方）が要る")?,
            priority,
        });
    }
    Ok(Config {
        url,
        token_file: text(&v, "token_file")?,
        socket,
        backoff_min_s: num(&v, "backoff_min_s", 1.0)?,
        backoff_max_s: num(&v, "backoff_max_s", 60.0)?,
        ping_s: num(&v, "ping_s", 30.0)?,
        rules,
        clock_speed: match v.get("clock") {
            None => 1.0,
            Some(c) => {
                only(c, CLOCK_KEYS, "clock")?;
                let sp = num(c, "speed", 1.0)?;
                if sp <= 0.0 {
                    return Err("clock.speed は正の数".into());
                }
                sp
            }
        },
        clock_start: match v.get("clock").and_then(|c| c.get("start_unix")) {
            None => None,
            Some(x) => Some(x.as_f64().ok_or("clock.start_unix は数")?),
        },
    })
}

fn flag(v: &Value, k: &str, d: bool) -> Result<bool, String> {
    match v.get(k) {
        None => Ok(d),
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(format!("{k} は true / false")),
    }
}

/// `07:00-11:00` → （始まりの分、終わりの分）
fn span(s: &str) -> Option<(u32, u32)> {
    let hm = |t: &str| {
        let (h, m) = t.trim().split_once(':')?;
        let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
        (h < 24 && m < 60).then_some(h * 60 + m)
    };
    let (a, b) = s.split_once('-')?;
    Some((hm(a)?, hm(b)?))
}

/// 座席の追加（return・morning・sitting_long）。enabled: true のときだけ
fn sub<'a>(r: &'a Value, k: &str, at: &str) -> Result<Option<&'a Value>, String> {
    let Some(o) = r.get(k) else { return Ok(None) };
    only(o, SUB_KEYS, &format!("{at}.{k}"))?;
    Ok(flag(o, "enabled", false)?.then_some(o))
}

fn say(o: &Value, kind: &str) -> Result<Say, String> {
    let d = defaults(kind);
    let priority = text(o, "priority")?.unwrap_or_else(|| d.2.into());
    if !["high", "normal", "low"].contains(&priority.as_str()) {
        return Err(format!("{kind}: priority は high / normal / low"));
    }
    Ok(Say {
        prompt: text(o, "prompt")?.unwrap_or_else(|| d.0.into()),
        fallback: text(o, "fallback")?.unwrap_or_else(|| d.1.into()),
        priority,
    })
}

/// r37 の種類ごとの既定の言い方（LLM への指示、決めた言い方、優先度）。r36 の seat・temp_low は設定に書く（既定なし）
pub fn defaults(kind: &str) -> (&'static str, &'static str, &'static str) {
    match kind {
        // r152: 部屋の暑さ
        "temp_high" => (
            "部屋が暑くなってきたことを伝え、水分補給や冷房・換気をすすめてください。",
            "室温が{value}度まで上がったよ、水分とって涼しくしよう。",
            "low",
        ),
        "co2" => (
            "部屋の二酸化炭素が多くなってきたことを伝え、換気をすすめてください。",
            "二酸化炭素が{value}ppmになったよ、窓を開けて換気しよう。",
            "normal",
        ),
        "humidity_low" => (
            "部屋が乾燥してきたことを伝え、のどや肌を気づかってください。",
            "湿度が{value}%まで下がったよ、水分をとってね。",
            "low",
        ),
        "pressure_change" => (
            "気圧が急に変わったことを伝え、何ヘクトパスカル上がったか下がったかを、数字で一言に入れて、体調を気づかってください。",
            "気圧が{value}ヘクトパスカル{dir}よ、体調に気をつけてね。",
            "normal",
        ),
        "dark" => ("部屋の明るさが変わった（話さない）", "部屋の明るさの知らせ", "low"),
        "return" => (
            "しばらく席を外していた相手が戻ってきました。短くおかえりと声をかけてください。",
            "おかえり、戻ってきたね。",
            "normal",
        ),
        "morning" => (
            "朝、机に来た相手に短くおはようと挨拶し、値があれば室温と二酸化炭素の値をそのまま添えてください。",
            "おはよう、今日もよろしくね。{extra}",
            "normal",
        ),
        "sitting_long" => (
            "長く座り続けている相手に、短く休憩をすすめてください。",
            "{value}分座りっぱなしだよ、少し立って休もう。",
            "normal",
        ),
        _ => ("", "", "normal"),
    }
}

const TOP_KEYS: &[&str] = &[
    "url",
    "token_file",
    "socket",
    "backoff_min_s",
    "backoff_max_s",
    "ping_s",
    "rules",
    "utc_offset_min",
    "clock",
];
const RULE_KEYS: &[&str] = &[
    "name",
    "type",
    "entity",
    "debounce_s",
    "min_interval_s",
    "min_away_s",
    "below",
    "rearm_margin",
    "cooldown_s",
    "prompt",
    "fallback",
    "priority",
    "enabled",
    "above",
    "window_s",
    "delta",
    "lux_below",
    "return",
    "morning",
    "sitting_long",
    "dark_entity",
    "dark_lux_below",
];
const SUB_KEYS: &[&str] = &[
    "enabled",
    "after_s",
    "repeat_s",
    "away_debounce_s",
    "window",
    "temp_entity",
    "co2_entity",
    "state_file",
    "min_away_s",
    "unknown_away_ok",
    "phone_entity",
    "phone_out_s",
    "prompt",
    "fallback",
    "priority",
];
const CLOCK_KEYS: &[&str] = &["speed", "start_unix"];

/// `--check-config` の結果。トークンの値はメッセージに入れない。
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    /// 有効なルールの実効値（既定を埋めたもの）。エラーで `parse` できないときは空
    pub report: String,
}

impl Check {
    /// 正常も警告だけも 0。エラーがあるとき 2。
    pub fn exit_code(&self) -> i32 {
        if self.errors.is_empty() {
            0
        } else {
            2
        }
    }

    pub fn render(&self) -> String {
        let mut o = String::new();
        o.push_str(&format!(
            "ha-bridge --check-config: エラー {}、警告 {}\n",
            self.errors.len(),
            self.warnings.len()
        ));
        for e in &self.errors {
            o.push_str(&format!("エラー: {e}\n"));
        }
        for w in &self.warnings {
            o.push_str(&format!("警告: {w}\n"));
        }
        o.push_str(&self.report);
        if !self.report.ends_with('\n') {
            o.push('\n');
        }
        o
    }
}

/// ネットワークにもトークンにも触らない。起動（`parse`）が拒む鍵はここでもエラー、
/// それ以外の知らない鍵は警告にしてから除き、実効値を出す。範囲の誤りは起動では見ない（ここだけエラー）。
pub fn check(src: &str) -> Check {
    let v: Value = match serde_json::from_str(src) {
        Ok(v) => v,
        Err(e) => {
            return Check {
                errors: vec![format!("設定の JSON が読めない: {e}")],
                warnings: Vec::new(),
                report: "実効値は出せない（JSON が読めない）\n".into(),
            };
        }
    };
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    walk_unknown(&v, TOP_KEYS, "設定", &mut errors, &mut warnings);
    if let Some(c) = v.get("clock") {
        walk_unknown(c, CLOCK_KEYS, "clock", &mut errors, &mut warnings);
    }
    if let Some(rules) = v.get("rules").and_then(|r| r.as_array()) {
        for (i, r) in rules.iter().enumerate() {
            let at = format!("rules[{i}]");
            walk_unknown(r, RULE_KEYS, &at, &mut errors, &mut warnings);
            for k in ["return", "morning", "sitting_long"] {
                if let Some(s) = r.get(k) {
                    walk_unknown(
                        s,
                        SUB_KEYS,
                        &format!("{at}.{k}"),
                        &mut errors,
                        &mut warnings,
                    );
                }
            }
        }
    }
    range_errors(&v, &mut errors, &mut warnings);
    let mut cleaned = v.clone();
    strip_unknown(&mut cleaned, TOP_KEYS);
    if let Some(c) = cleaned.get_mut("clock") {
        strip_unknown(c, CLOCK_KEYS);
    }
    if let Some(rules) = cleaned.get_mut("rules").and_then(|r| r.as_array_mut()) {
        for r in rules {
            strip_unknown(r, RULE_KEYS);
            for k in ["return", "morning", "sitting_long"] {
                if let Some(s) = r.get_mut(k) {
                    strip_unknown(s, SUB_KEYS);
                }
            }
        }
    }
    let report = match parse(&cleaned.to_string()) {
        Ok(c) => report_of(&v, &c),
        Err(e) => {
            if !errors.iter().any(|x| x == &e) {
                errors.push(e);
            }
            "実効値は出せない（エラーがある）\n".into()
        }
    };
    Check {
        errors,
        warnings,
        report,
    }
}

fn walk_unknown(
    v: &Value,
    keys: &[&str],
    at: &str,
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let Some(o) = v.as_object() else {
        errors.push(format!("{at}: オブジェクトで書いてください"));
        return;
    };
    for k in o.keys() {
        if token_key(k) {
            errors.push(format!(
                "{at}: トークンは設定ファイルに書かないでください（HA_TOKEN か token_file）"
            ));
        } else if !k.starts_with('_') && !keys.contains(&k.as_str()) {
            warnings.push(format!("{at}: 知らない鍵 {k}"));
        }
    }
}

fn strip_unknown(v: &mut Value, keys: &[&str]) {
    if let Some(o) = v.as_object_mut() {
        o.retain(|k, _| token_key(k) || k.starts_with('_') || keys.contains(&k.as_str()));
    }
}

fn num_of(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}

fn nonneg(v: &Value, k: &str, at: &str, errors: &mut Vec<String>) {
    let Some(x) = v.get(k) else { return };
    match x.as_f64() {
        Some(n) if n < 0.0 => errors.push(format!("{at}: {k} は 0 以上（今は {n}）")),
        Some(_) => {}
        None => errors.push(format!("{at}: {k} は数で書いてください")),
    }
}

fn range_errors(v: &Value, errors: &mut Vec<String>, warnings: &mut Vec<String>) {
    for k in ["backoff_min_s", "backoff_max_s", "ping_s"] {
        nonneg(v, k, "設定", errors);
    }
    if let Some(p) = num_of(v, "ping_s") {
        if p == 0.0 {
            errors.push("設定: ping_s は 0 より大きく（0 だと切れの判定ができない）".into());
        }
    }
    let bmin = num_of(v, "backoff_min_s").unwrap_or(1.0);
    let bmax = num_of(v, "backoff_max_s").unwrap_or(60.0);
    if bmin > bmax {
        errors.push(format!(
            "設定: backoff_min_s（{bmin}）が backoff_max_s（{bmax}）より大きい"
        ));
    }
    if let Some(x) = v.get("utc_offset_min") {
        match x.as_f64() {
            Some(n) if (-840.0..=840.0).contains(&n) => {}
            Some(n) => errors.push(format!(
                "設定: utc_offset_min は -840〜840（分。UTC の −14 時間〜+14 時間）（今は {n}）"
            )),
            None => errors.push("設定: utc_offset_min は数で書いてください".into()),
        }
    }
    if let Some(c) = v.get("clock") {
        nonneg(c, "speed", "clock", errors);
        if let Some(sp) = num_of(c, "speed") {
            if sp == 0.0 {
                errors.push("clock.speed は正の数".into());
            }
        }
        if let Some(x) = c.get("start_unix") {
            if x.as_f64().is_none() {
                errors.push("clock.start_unix は数".into());
            }
        }
    }
    let Some(rules) = v.get("rules").and_then(|r| r.as_array()) else {
        return;
    };
    for (i, r) in rules.iter().enumerate() {
        let at = format!("rules[{i}]");
        let Some(o) = r.as_object() else { continue };
        let ty = match o.get("type").and_then(|t| t.as_str()) {
            Some(t) => t,
            None => continue,
        };
        for k in [
            "debounce_s",
            "min_interval_s",
            "min_away_s",
            "below",
            "above",
            "rearm_margin",
            "cooldown_s",
            "window_s",
            "delta",
            "lux_below",
        ] {
            nonneg(r, k, &at, errors);
        }
        let (margin_def, thresh_key, thresh_def) = match ty {
            "temp_low" => (Some(1.0), Some("below"), Some(18.0)),
            "temp_high" => (Some(1.0), Some("above"), Some(28.0)),
            "co2" => (Some(100.0), Some("above"), Some(1000.0)),
            "humidity_low" => (Some(5.0), Some("below"), Some(30.0)),
            _ => (None, None, None),
        };
        if let (Some(md), Some(tk), Some(td)) = (margin_def, thresh_key, thresh_def) {
            let m = num_of(r, "rearm_margin").unwrap_or(md);
            let t = num_of(r, tk).unwrap_or(td);
            if m > t {
                errors.push(format!(
                    "{at}: rearm_margin（{m}）がしきい値 {tk}（{t}）より大きい（戻りの幅がしきい値を超えると再武装しにくい）"
                ));
            }
        }
        // r152: 暑さのしきい値（15〜45 ℃）
        if ty == "temp_high" {
            let t = num_of(r, "above").unwrap_or(28.0);
            if t >= 0.0 && !(15.0..=45.0).contains(&t) {
                errors.push(format!("{at}: temp_high の above は 15〜45 ℃（今は {t}）"));
            }
        }
        if let Some(w) = o.get("window_s").and_then(|x| x.as_f64()) {
            if w == 0.0 {
                errors.push(format!("{at}: window_s は 0 より大きく"));
            }
        }
        for (k, label) in [
            ("return", "return"),
            ("morning", "morning"),
            ("sitting_long", "sitting_long"),
        ] {
            let Some(s) = r.get(k) else { continue };
            let sat = format!("{at}.{label}");
            for nk in [
                "after_s",
                "repeat_s",
                "away_debounce_s",
                "min_away_s",
                "phone_out_s",
            ] {
                nonneg(s, nk, &sat, errors);
            }
            match s.get("window") {
                Some(Value::String(w)) => match span(w) {
                    None => errors.push(format!("{sat}: window は 07:00-11:00 の形")),
                    Some((a, b)) if b <= a => warnings.push(format!(
                        "{sat}: window の終わりが始まり以前（{w}）。朝の判定は start 以上 end 未満なので、この帯には入らない"
                    )),
                    Some(_) => {}
                },
                Some(Value::Null) | None => {}
                Some(_) => errors.push(format!("{sat}: window は 07:00-11:00 の形")),
            }
            if let Some(p) = s.get("priority").and_then(|x| x.as_str()) {
                if !["high", "normal", "low"].contains(&p) {
                    errors.push(format!("{sat}: priority は high / normal / low"));
                }
            }
        }
        if let Some(p) = o.get("priority").and_then(|x| x.as_str()) {
            if !["high", "normal", "low"].contains(&p) {
                errors.push(format!("{at}: priority は high / normal / low"));
            }
        }
    }
}

fn report_of(raw: &Value, c: &Config) -> String {
    let mut o = String::new();
    o.push_str(&format!(
        "接続: url={} socket={} backoff {}–{} 秒 ping {} 秒 時計 {} 倍{}\n",
        c.url,
        c.socket,
        c.backoff_min_s,
        c.backoff_max_s,
        c.ping_s,
        c.clock_speed,
        match c.clock_start {
            Some(t) => format!(" start_unix={t}"),
            None => String::new(),
        }
    ));
    o.push_str(&format!(
        "token_file: {}（中身は読まない。表示しない）\n",
        if c.token_file.is_some() {
            "設定あり"
        } else {
            "なし（環境変数 HA_TOKEN）"
        }
    ));
    let off = raw.get("utc_offset_min").and_then(|x| x.as_f64());
    o.push_str(&format!(
        "utc_offset_min: {} 分{}\n",
        off.unwrap_or(540.0),
        if off.is_none() { "（既定）" } else { "" }
    ));
    let mut disabled = Vec::new();
    if let Some(rules) = raw.get("rules").and_then(|r| r.as_array()) {
        for r in rules {
            let ty = r.get("type").and_then(|t| t.as_str()).unwrap_or("?");
            let legacy = matches!(ty, "seat" | "temp_low");
            let enabled = match r.get("enabled") {
                Some(Value::Bool(b)) => *b,
                None => legacy,
                _ => false,
            };
            if !enabled {
                let name = r.get("name").and_then(|n| n.as_str()).unwrap_or(ty);
                disabled.push(format!("{name}（{ty}）"));
            }
        }
    }
    o.push_str(&format!("有効なルール: {}\n", c.rules.len()));
    if disabled.is_empty() {
        o.push_str("無効なルール: なし\n");
    } else {
        o.push_str(&format!("無効なルール: {}\n", disabled.join("、")));
    }
    for r in &c.rules {
        o.push_str(&format!(
            "- {} type={} entity={} priority={}\n",
            r.name,
            kind_name(&r.kind),
            r.entity,
            r.priority
        ));
        o.push_str(&format!(
            "  prompt: {}\n  fallback: {}\n",
            r.prompt, r.fallback
        ));
        match &r.kind {
            RuleKind::Seat {
                debounce_s,
                min_interval_s,
                min_away_s,
                ret,
                morning,
                sit,
                dark,
            } => {
                o.push_str(&format!(
                    "  debounce_s={debounce_s} 秒 min_interval_s={min_interval_s} 秒 min_away_s={min_away_s} 秒\n"
                ));
                match dark {
                    Some((e, l)) => o.push_str(&format!(
                        "  dark_entity={e} dark_lux_below={}（暗い間の在席を疑う）\n",
                        l.map_or("なし（照明の on/off）".into(), |v| v.to_string())
                    )),
                    None => o.push_str("  dark_entity: なし\n"),
                }
                match ret {
                    Some(x) => o.push_str(&format!(
                        "  return: 有効 after_s={} 秒 priority={} phone_entity={} phone_out_s={} 秒\n",
                        x.after_s,
                        x.say.priority,
                        x.phone_entity.as_deref().unwrap_or("なし"),
                        x.phone_out_s
                    )),
                    None => o.push_str("  return: 無効\n"),
                }
                match morning {
                    Some(m) => o.push_str(&format!(
                        "  morning: 有効 window={:02}:{:02}-{:02}:{:02} min_away_s={} 秒 unknown_away_ok={} offset_s={} 秒 temp_entity={} co2_entity={} state_file={}\n",
                        m.start_min / 60,
                        m.start_min % 60,
                        m.end_min / 60,
                        m.end_min % 60,
                        m.min_away_s,
                        m.unknown_away_ok,
                        m.offset_s,
                        m.temp_entity.as_deref().unwrap_or("なし"),
                        m.co2_entity.as_deref().unwrap_or("なし"),
                        if m.state_file.is_some() { "あり" } else { "なし" }
                    )),
                    None => o.push_str("  morning: 無効\n"),
                }
                match sit {
                    Some(s) => o.push_str(&format!(
                        "  sitting_long: 有効 after_s={} 秒 repeat_s={} 秒 away_debounce_s={} 秒\n",
                        s.after_s, s.repeat_s, s.away_debounce_s
                    )),
                    None => o.push_str("  sitting_long: 無効\n"),
                }
            }
            RuleKind::TempLow {
                below,
                rearm_margin,
                cooldown_s,
            } => o.push_str(&format!(
                "  below={below} ℃ rearm_margin={rearm_margin} ℃ cooldown_s={cooldown_s} 秒\n"
            )),
            RuleKind::Threshold {
                kind,
                above,
                at,
                rearm_margin,
                cooldown_s,
            } => {
                let unit = match *kind {
                    "co2" => "ppm",
                    "temp_high" => "℃",
                    _ => "%",
                };
                let how = if *above {
                    "以上側 above"
                } else {
                    "未満側 below"
                };
                o.push_str(&format!(
                    "  {how}={at} {unit} rearm_margin={rearm_margin} cooldown_s={cooldown_s} 秒\n"
                ));
            }
            RuleKind::PressureChange {
                window_s,
                delta,
                cooldown_s,
            } => o.push_str(&format!(
                "  window_s={window_s} 秒 delta={delta} hPa cooldown_s={cooldown_s} 秒\n"
            )),
            RuleKind::Dark { lux_below } => match lux_below {
                Some(x) => o.push_str(&format!("  lux_below={x} lx（未満で暗い）\n")),
                None => o.push_str("  照明の on/off（lux_below なし）\n"),
            },
        }
    }
    o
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_prompt_asks_for_the_number_without_changing_the_fallback() {
        let (prompt, fallback, priority) = defaults("pressure_change");
        assert!(prompt.contains("何ヘクトパスカル上がったか下がったかを、数字で一言に入れて"));
        assert!(prompt.contains("体調を気づかってください"));
        assert_eq!(
            fallback,
            "気圧が{value}ヘクトパスカル{dir}よ、体調に気をつけてね。"
        );
        assert_eq!(priority, "normal");
        assert!(
            prompt.chars().count() <= 80,
            "本体は頼みを 80 字で切る（今 {} 字）",
            prompt.chars().count()
        );
    }

    #[test]
    fn example_file_parses() {
        let src = include_str!("../ha-bridge.example.json");
        let c = parse(src).unwrap();
        assert_eq!(c.url, "ws://127.0.0.1:8123/api/websocket");
        // 例は編集用に全ルールへ enabled: false を書いてある（写して起動しても黙る）。
        // seat / temp_low のパーサー既定（鍵が無いとき有効）は変えていない。下の legacy のテスト。
        assert!(c.rules.is_empty());
        assert!(c.token_file.is_none());
        assert_eq!(c.clock_speed, 1.0);
        let chk = check(src);
        assert!(chk.errors.is_empty(), "{:?}", chk.errors);
        assert!(chk.warnings.is_empty(), "{:?}", chk.warnings);
        assert_eq!(chk.exit_code(), 0);
        let shown = chk.render();
        assert!(shown.contains("有効なルール: 0"));
        assert!(!shown.contains("dummy-secret"));
    }

    #[test]
    fn legacy_omitted_enabled_still_turns_seat_and_temp_on() {
        let src = r#"{
            "_comment": "r36 の形。enabled を書かない seat と temp_low は有効",
            "_note": "説明の鍵は無視する",
            "url": "ws://127.0.0.1:8123/api/websocket",
            "socket": "/tmp/desk-companion-ext.sock",
            "rules": [
                {"name":"seat","type":"seat","entity":"binary_sensor.desk_seat","debounce_s":2.5,"min_interval_s":1800,"priority":"normal","prompt":"p","fallback":"f",
                 "return":{"enabled":false,"after_s":600,"_comment":"まだ使わない"},
                 "morning":{"enabled":false,"window":"04:00-11:00"},
                 "sitting_long":{"enabled":false,"after_s":5400}},
                {"name":"cold","type":"temp_low","entity":"sensor.room_temperature","below":18.0,"rearm_margin":1.0,"cooldown_s":1800,"priority":"high","prompt":"p","fallback":"f"},
                {"name":"co2","type":"co2","enabled":false,"entity":"sensor.room_co2"}
            ]
        }"#;
        let c = parse(src).unwrap();
        assert_eq!(c.rules.len(), 2);
        assert!(
            matches!(c.rules[0].kind, RuleKind::Seat { min_interval_s, ret: None, morning: None, sit: None, .. } if min_interval_s == 1800.0)
        );
        assert!(
            matches!(c.rules[1].kind, RuleKind::TempLow { below, rearm_margin, .. } if below == 18.0 && rearm_margin == 1.0)
        );
        let chk = check(src);
        assert!(chk.errors.is_empty(), "{:?}", chk.errors);
        assert!(chk.warnings.is_empty(), "{:?}", chk.warnings);
    }

    #[test]
    fn r37_rules_when_enabled_use_provisional_defaults() {
        let src = include_str!("../ha-bridge.example.json")
            .replace("\"enabled\": false", "\"enabled\": true");
        let c = parse(&src).unwrap();
        assert_eq!(c.rules.len(), 7);
        let RuleKind::Seat {
            ret: Some(r),
            morning: Some(m),
            sit: Some(s),
            ..
        } = &c.rules[0].kind
        else {
            panic!()
        };
        assert_eq!(
            (r.after_s, s.after_s, s.repeat_s, s.away_debounce_s),
            (600.0, 5400.0, 5400.0, 120.0)
        );
        assert_eq!((m.start_min, m.end_min, m.offset_s), (240, 660, 32_400));
        assert_eq!((m.min_away_s, m.unknown_away_ok), (7200.0, true));
        assert!(m.say.fallback.contains("{extra}"));
        assert!(
            matches!(c.rules[2].kind, RuleKind::Threshold { kind: "temp_high", above: true, at, rearm_margin, cooldown_s } if at == 28.0 && rearm_margin == 1.0 && cooldown_s == 3600.0)
        );
        assert!(
            matches!(c.rules[3].kind, RuleKind::Threshold { kind: "co2", above: true, at, rearm_margin, .. } if at == 1000.0 && rearm_margin == 100.0)
        );
        assert!(
            matches!(c.rules[4].kind, RuleKind::Threshold { kind: "humidity_low", above: false, at, rearm_margin, .. } if at == 30.0 && rearm_margin == 5.0)
        );
        assert!(
            matches!(c.rules[5].kind, RuleKind::PressureChange { window_s, delta, cooldown_s } if window_s == 10800.0 && delta == 4.0 && cooldown_s == 10800.0)
        );
        assert!(matches!(
            c.rules[6].kind,
            RuleKind::Dark { lux_below: None }
        ));
        assert_eq!(
            c.rules[3].fallback,
            "二酸化炭素が{value}ppmになったよ、窓を開けて換気しよう。"
        );
        assert!(parse(&src.replace("\"04:00-11:00\"", "\"4時\"")).is_err());
        assert!(parse(&src.replace("\"after_s\": 600", "\"after_s\": 600, \"bogus\": 1")).is_err());
    }

    #[test]
    fn mistakes_and_tokens_are_refused() {
        let base = r#"{"url":"ws://h:8123/api/websocket","socket":"/tmp/x.sock","rules":[]}"#;
        assert!(parse(base).is_ok());
        assert!(
            parse(&base.replace("\"rules\"", "\"access_token\":\"abc\",\"rules\""))
                .unwrap_err()
                .contains("トークン")
        );
        assert!(parse(&base.replace("\"rules\"", "\"ruls\":1,\"rules\""))
            .unwrap_err()
            .contains("知らない鍵"));
        assert!(parse(&base.replace("ws://", "wss://")).is_err());
        let bad = base.replace(
            "[]",
            r#"[{"type":"seat","entity":"x","prompt":"p","fallback":"f","priority":"urgent"}]"#,
        );
        assert!(parse(&bad).is_err());
    }

    #[test]
    fn check_warns_unknown_keys_and_ignores_underscore() {
        let base = r#"{"url":"ws://h:8123/api/websocket","socket":"/tmp/x.sock","rules":[],"_comment":"説明","_note":"これも説明"}"#;
        let ok = check(base);
        assert!(ok.errors.is_empty(), "{:?}", ok.errors);
        assert!(ok.warnings.is_empty(), "{:?}", ok.warnings);
        assert_eq!(ok.exit_code(), 0);
        let typo = check(&base.replace("\"rules\"", "\"ruls\": 1, \"rules\""));
        assert!(typo.errors.is_empty(), "{:?}", typo.errors);
        assert!(typo.warnings.iter().any(|w| w.contains("知らない鍵 ruls")));
        assert_eq!(typo.exit_code(), 0);
        assert!(parse(&base.replace("\"rules\"", "\"ruls\": 1, \"rules\"")).is_err());
    }

    #[test]
    fn check_rejects_range_window_offset_and_hides_token_text() {
        let base = r#"{"url":"ws://h:8123/api/websocket","socket":"/tmp/x.sock","utc_offset_min":540,"rules":[]}"#;
        let neg = check(&base.replace(
            "\"rules\":[]",
            r#""rules":[{"name":"co2","type":"co2","enabled":false,"entity":"e","above":-3}]"#,
        ));
        assert!(neg
            .errors
            .iter()
            .any(|e| e.contains("above") && e.contains("0 以上")));
        assert_eq!(neg.exit_code(), 2);
        assert!(parse(&base.replace(
            "\"rules\":[]",
            r#""rules":[{"name":"co2","type":"co2","enabled":false,"entity":"e","above":-3}]"#,
        ))
        .is_ok());
        let hyst = check(&base.replace(
            "\"rules\":[]",
            r#""rules":[{"name":"co2","type":"co2","enabled":true,"entity":"e","above":100,"rearm_margin":150,"prompt":"p","fallback":"f"}]"#,
        ));
        assert!(hyst.errors.iter().any(|e| e.contains("rearm_margin")));
        let win = check(&base.replace(
            "\"rules\":[]",
            r#""rules":[{"name":"seat","type":"seat","enabled":true,"entity":"e","prompt":"p","fallback":"f","morning":{"enabled":true,"window":"4時"}}]"#,
        ));
        assert!(win.errors.iter().any(|e| e.contains("window")));
        let off = check(&base.replace("540", "900"));
        assert!(off.errors.iter().any(|e| e.contains("utc_offset_min")));
        assert!(check(&base.replace("540", "-720")).errors.is_empty());
        let secret = "dummy-secret-value-not-a-token";
        let leaked = check(&format!(
            r#"{{"url":"ws://h:8123/api/websocket","socket":"/tmp/x.sock","access_token":"{secret}","rules":[]}}"#
        ));
        assert!(leaked.errors.iter().any(|e| e.contains("トークン")));
        assert!(!leaked.render().contains(secret));
        assert_eq!(leaked.exit_code(), 2);
    }

    #[test]
    fn sample_files_pass_check_without_warnings() {
        for src in [
            include_str!("../../examples/ha-rules/minimal.json"),
            include_str!("../../examples/ha-rules/all-rules.json"),
            include_str!("../../examples/ha-rules/night-friendly.json"),
            include_str!("../../examples/ha-rules/test-clock.json"),
            include_str!("../../examples/ha-rules/room-air.json"),
        ] {
            let c = check(src);
            assert!(c.errors.is_empty(), "{}", c.render());
            assert!(c.warnings.is_empty(), "{}", c.render());
            assert_eq!(c.exit_code(), 0);
        }
        let all = parse(include_str!("../../examples/ha-rules/all-rules.json")).unwrap();
        assert_eq!(all.rules.len(), 6);
        let mini = parse(include_str!("../../examples/ha-rules/minimal.json")).unwrap();
        assert!(matches!(
            &mini.rules[0].kind,
            RuleKind::Seat {
                ret: Some(_),
                morning: None,
                sit: None,
                ..
            }
        ));
        let clock = parse(include_str!("../../examples/ha-rules/test-clock.json")).unwrap();
        assert_eq!(clock.clock_speed, 600.0);
        assert_eq!(clock.clock_start, Some(1_793_824_200.0));
        let air = parse(include_str!("../../examples/ha-rules/room-air.json")).unwrap();
        assert_eq!(air.rules.len(), 3);
        assert_eq!(
            air.rules[0].entity,
            "sensor.co2sensa_wen_shi_du_ji_0c_temperature"
        );
        assert_eq!(
            air.rules[1].entity,
            "sensor.co2sensa_wen_shi_du_ji_0c_temperature"
        );
        assert_eq!(
            air.rules[2].entity,
            "sensor.co2sensa_wen_shi_du_ji_0c_humidity"
        );
        assert!(matches!(
            air.rules[0].kind,
            RuleKind::TempLow { below, rearm_margin, cooldown_s }
            if below == 18.0 && rearm_margin == 1.0 && cooldown_s == 3600.0
        ));
        assert_eq!(air.rules[0].priority, "low");
        assert!(matches!(
            air.rules[1].kind,
            RuleKind::Threshold { kind: "temp_high", above: true, at, rearm_margin, cooldown_s }
            if at == 28.0 && rearm_margin == 1.0 && cooldown_s == 3600.0
        ));
        assert_eq!(air.rules[1].priority, "low");
        assert!(matches!(
            air.rules[2].kind,
            RuleKind::Threshold { kind: "humidity_low", above: false, at, rearm_margin, cooldown_s }
            if at == 35.0 && rearm_margin == 5.0 && cooldown_s == 7200.0
        ));
        assert_eq!(air.rules[2].priority, "low");
    }

    #[test]
    fn r152_temp_high_parses_with_defaults_and_checks_range() {
        let base = r#"{"url":"ws://h:8123/api/websocket","socket":"/tmp/x.sock","rules":[]}"#;
        // enabled を書かない temp_high は無効（legacy でない）
        let omitted = parse(&base.replace(
            "[]",
            r#"[{"name":"hot","type":"temp_high","entity":"sensor.t"}]"#,
        ))
        .unwrap();
        assert!(omitted.rules.is_empty());

        // enabled: true で既定値が埋まる
        let src = base.replace(
            "[]",
            r#"[{"name":"hot","type":"temp_high","enabled":true,"entity":"sensor.t"}]"#,
        );
        let cfg = parse(&src).unwrap();
        assert_eq!(cfg.rules.len(), 1);
        assert!(matches!(
            cfg.rules[0].kind,
            RuleKind::Threshold {
                kind: "temp_high",
                above: true,
                at: 28.0,
                rearm_margin: 1.0,
                cooldown_s: 3600.0,
            }
        ));
        assert_eq!(cfg.rules[0].priority, "low");
        assert_eq!(cfg.rules[0].prompt, defaults("temp_high").0);
        assert_eq!(cfg.rules[0].fallback, defaults("temp_high").1);
        assert!(defaults("temp_high").0.chars().count() <= 80);

        let chk = check(&src);
        assert_eq!(chk.exit_code(), 0);
        assert!(chk.render().contains("above=28 ℃"));

        // 範囲外（15〜45 の外）は検査エラー
        let low_err = check(&base.replace(
            "[]",
            r#"[{"name":"hot","type":"temp_high","enabled":true,"entity":"sensor.t","above":10}]"#,
        ));
        assert_eq!(low_err.exit_code(), 2);
        assert!(low_err.errors.iter().any(|e| e.contains("15〜45")));

        let high_err = check(&base.replace(
            "[]",
            r#"[{"name":"hot","type":"temp_high","enabled":true,"entity":"sensor.t","above":50}]"#,
        ));
        assert_eq!(high_err.exit_code(), 2);
        assert!(high_err.errors.iter().any(|e| e.contains("15〜45")));
    }
}
