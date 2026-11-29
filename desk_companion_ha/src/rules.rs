//! r36: イベント側の抑制。時刻（秒）は呼び手が渡す（実時間を待たずに確かめられるように）。
//!
//! - 座席（seat）: "on" が `debounce_s` 続いたら 1 回。前に出してから `min_interval_s` 未満なら黙る（既定 1800 秒）。
//!   "off" に戻ったら次の "on" を待つ。初期状態（get_states）では出さない（初めから "on" なら、一度 "off" になるまで出さない）
//! - 気温の下がり（temp_low）: 値が `below` 未満になったら 1 回（武装が外れる）。`below + rearm_margin` 以上に戻ったら
//!   再武装。再武装しても、前に出してから `cooldown_s` 未満なら黙る。初期値が `below` 未満なら武装していない（話さない）
//! - "unavailable" / "unknown" / 読めない値: 状態を変えない（ちらつき扱い）
//!
//! r37 で足したもの（どれも設定で有効にしたときだけ。既定は無効）
//! - しきい値（threshold）: CO2 の上限（co2、`above`）・気温の上がり（r152: temp_high、`above`）・湿度の下限（humidity_low、`below`）。戻りの幅と冷却は temp_low と同じ考え
//! - 気圧の急変（pressure_change）: `window_s` の間の最高・最低と今の値の差が `delta` 以上（上がり・下がりとも）。履歴はメモリの中だけ
//! - 座席の追加（同じ "on" の 1 回の判定で出すのは 1 つまで。優先は 朝の一言 → おかえり → 従来の座席）
//!   - 朝の一言（morning）: 朝の時間帯のその日最初の "on"。室温・CO2 が分かれば添える。1 日 1 回（任意で状態ファイル）。
//!     r38: 時間帯の既定を 04:00-11:00 に広げ、`min_away_s`（既定 120 分）以上離れていた後の "on" だけを起床とみなす
//!   - おかえり（return）: `after_s` 以上離れてから戻った。座席の最小間隔は使わない。話したら座席の最後の時刻も更新
//!     r98: `phone_entity`（HA の person か device_tracker）を書くと、離れている間にその iPhone が家の外（state が
//!     "home" 以外）に合わせて `phone_out_s` 以上いて、今は "home" のときだけおかえり。家の中で席を外しただけなら
//!     従来の座席の判定へ回る。外にいた記録はメモリの中だけ（ha-bridge を起動し直すと、その時点からの記録になる）
//!   - 座りっぱなし（sitting_long）: "on" のまま `after_s` で 1 回、その後 `repeat_s` ごと。`away_debounce_s` 以内の
//!     "off" は座り続けとみなす（そのときは座席・おかえりも出さない）
//! - r105: 座席に `dark_entity`（照明か照度。`dark_lux_below` 未満で暗い）を書くと、部屋が暗い間の "on" を疑う
//!   （人感センサーが夜中に 5 時間「いる」になった。2026-11-10）。朝の時間帯に暗いまま座っても朝の一言は出さず、暗いうちに
//!   座り始めた "on" のまま朝の時間帯に明るくなったら、そのときに朝の一言。座りっぱなしは暗い間を数えず、明るくなってから数える
//! - 暗さ（dark）: 照明（on/off）か照度（`lux_below` 未満で暗い）を kind "context"（value dark / bright）で本体へ渡す。
//!   これは話す知らせではない（初期状態でも渡す）。本体の `--ext-dark-policy thin` が使う

/// 話すときの言い方（LLM への短い指示・決めた言い方・優先度）。
#[derive(Debug, Clone, PartialEq)]
pub struct Say {
    pub prompt: String,
    pub fallback: String,
    pub priority: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Return {
    pub after_s: f64,
    /// r98: 外出の判定に使う iPhone（HA の person.* / device_tracker.*）。None なら離れた長さだけで決める
    pub phone_entity: Option<String>,
    /// r98: 離れている間に、iPhone が家の外にいた長さ（合計の秒）の下限
    pub phone_out_s: f64,
    pub say: Say,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Morning {
    /// 朝の時間帯（その日の分。`start_min <= m < end_min`）
    pub start_min: u32,
    pub end_min: u32,
    /// 地域の時差（秒。既定 +9 時間）
    pub offset_s: i64,
    pub temp_entity: Option<String>,
    pub co2_entity: Option<String>,
    /// 1 日 1 回を起動し直しても守るための状態ファイル（任意。リポジトリの外。日の番号だけを書く）
    pub state_file: Option<String>,
    /// r38: 「起床」とみなす離席の長さ（秒。既定 7200）。これより短い離席からの座席は朝の一言にしない
    pub min_away_s: f64,
    /// r38: 離席の長さが分からない（ha-bridge の起動・つなぎ直しの後の最初の座席）ときに朝の一言にするか（既定 true）
    pub unknown_away_ok: bool,
    pub say: Say,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sit {
    pub after_s: f64,
    pub repeat_s: f64,
    pub away_debounce_s: f64,
    pub say: Say,
}

#[derive(Debug, Clone, PartialEq)]
// 規則は起動時に数個作るだけなので、大きさの差は気にしない。
#[allow(clippy::large_enum_variant)]
pub enum RuleKind {
    Seat {
        debounce_s: f64,
        min_interval_s: f64,
        /// r94: 従来の座席の一言は、この秒数以上「いない」が続いた後の "on" だけ（0 で従来どおり）。
        /// ミリ波の人感センサーは、座ったまま動かないと 1〜2 分「いない」になることがある（オーナーの話 2026-11-09「席にいる間にしゃべっちゃったかも」）
        min_away_s: f64,
        ret: Option<Return>,
        morning: Option<Box<Morning>>,
        sit: Option<Sit>,
        /// r105: 部屋の暗さ（entity と照度のしきい。None なら照明の on/off）
        dark: Option<(String, Option<f64>)>,
    },
    TempLow {
        below: f64,
        rearm_margin: f64,
        cooldown_s: f64,
    },
    /// r37: co2（above=true）・humidity_low（above=false）、r152: temp_high（above=true）
    Threshold {
        kind: &'static str,
        above: bool,
        at: f64,
        rearm_margin: f64,
        cooldown_s: f64,
    },
    PressureChange {
        window_s: f64,
        delta: f64,
        cooldown_s: f64,
    },
    Dark {
        lux_below: Option<f64>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub name: String,
    pub entity: String,
    pub kind: RuleKind,
    /// 本体の LLM に渡す短い指示（値は本体が足す）
    pub prompt: String,
    /// LLM が使えないときの決めた言い方（`{value}` を値に置き換える）
    pub fallback: String,
    /// "high" / "normal" / "low"
    pub priority: String,
}

/// 外に出すイベント（本体へ 1 行 JSON にする前）。
#[derive(Debug, Clone, PartialEq)]
pub struct Fire {
    pub rule: String,
    pub kind: &'static str,
    pub entity: String,
    pub value: String,
    pub prompt: String,
    pub fallback: String,
    pub priority: String,
}

impl Fire {
    /// 本体へ渡す形（`desk_companion_bridge::Event`）として見る。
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

/// HA の state の文字列の読み。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reading {
    On,
    Off,
    Num(f64),
    /// "unavailable" / "unknown" / 空 / 読めない
    Unknown,
}

pub fn read_state(s: &str) -> Reading {
    match s.trim() {
        "on" => Reading::On,
        "off" => Reading::Off,
        "" | "unavailable" | "unknown" | "none" | "None" => Reading::Unknown,
        t => t
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Reading::Num)
            .unwrap_or(Reading::Unknown),
    }
}

/// 2026-11-22: 測りものの値がこれより古ければ（HA が最後に受けてから。センサーの連携が止まって、HA が再起動のたびに
/// 前の値を戻していた）読めない値とみなす（朝の一言に添えない・しきい値の初期化に使わない）
pub const STALE_S: f64 = 6.0 * 3600.0;

/// 室内の測りもの（気温・湿度・CO2・気圧）の読み。ちょうど 0 は電池切れなどで壊れたセンサーが出す値なので、
/// 読めない（Unknown）とみなす（2026-11-22: CO2 センサーが気温 0・湿度 0 を出し続け、朝の一言が「室温0度」になった）
pub fn read_measure(s: &str) -> Reading {
    match read_state(s) {
        Reading::Num(0.0) => Reading::Unknown,
        r => r,
    }
}

#[derive(Debug, Clone, Default)]
struct SeatState {
    /// 落ち着いた（debounce を過ぎた）状態が "on" か
    stable_on: bool,
    /// "on" になった時刻（debounce の途中）
    pending_since: Option<f64>,
    /// 初期状態を受けたか
    primed: bool,
    last_fire: Option<f64>,
    /// r37: 落ち着いた "on" から "off" になった時刻（離れた長さを測る）
    off_since: Option<f64>,
    /// r37: 座り始め（座りっぱなし）と、次に知らせる時刻
    sit_start: Option<f64>,
    next_sit: f64,
    /// r37: 朝の一言を出した日（地域の日の番号）
    morning_day: Option<i64>,
    /// r37: 朝の一言に添える値（entity → 値）
    /// （entity, 値, その値を HA が受けた時刻）
    seen: Vec<(String, f64, f64)>,
    /// r98: iPhone の外出の記録
    phone: PhoneLog,
    /// r105: 部屋が暗いか（分からなければ None）と、暗いから明るくなったところか（次の tick で見る）
    dark: Option<bool>,
    bright_edge: bool,
    /// r105: 今の "on" は暗い間に始まったか
    on_in_dark: bool,
}

/// r98: iPhone が家の外にいた区間（新しいものから数個だけ。メモリの中だけ）
#[derive(Debug, Clone, Default)]
struct PhoneLog {
    /// 最後に分かった状態が家か（unknown / unavailable は変えない）
    home: Option<bool>,
    /// 今外にいるなら、外に出た（または外と分かった）時刻
    out_since: Option<f64>,
    /// 終わった外出（出た時刻, 戻った時刻）
    outs: Vec<(f64, f64)>,
}

const PHONE_OUTS_KEEP: usize = 8;

impl PhoneLog {
    fn see(&mut self, state: &str, now: f64) {
        let home = match state.trim() {
            "" | "unavailable" | "unknown" | "none" | "None" => return,
            "home" => true,
            _ => false,
        };
        match (self.home, home) {
            (Some(false), true) => {
                if let Some(o) = self.out_since.take() {
                    self.outs.push((o, now));
                    if self.outs.len() > PHONE_OUTS_KEEP {
                        self.outs.remove(0);
                    }
                }
            }
            (Some(false), false) => {}
            (_, false) => self.out_since = Some(now),
            _ => {}
        }
        self.home = Some(home);
    }

    /// `from`〜`to` の間に外にいた秒（合計）
    fn out_within(&self, from: f64, to: f64) -> f64 {
        let ov = |a: f64, b: f64| (b.min(to) - a.max(from)).max(0.0);
        let mut t: f64 = self.outs.iter().map(|&(a, b)| ov(a, b)).sum();
        if let Some(o) = self.out_since {
            t += ov(o, to);
        }
        t
    }
}

#[derive(Debug, Clone, Default)]
struct TempState {
    armed: bool,
    primed: bool,
    last_fire: Option<f64>,
    last_value: Option<f64>,
}

#[derive(Debug, Clone, Default)]
struct PressState {
    hist: Vec<(f64, f64)>,
    last_fire: Option<f64>,
}

#[derive(Debug, Clone)]
enum St {
    Seat(SeatState),
    Temp(TempState),
    Press(PressState),
    Dark(Option<bool>),
}

/// 1 つのルールと、その状態。
pub struct Engine {
    pub rule: Rule,
    st: St,
    /// 黙った理由の記録（確かめ用。最後の 1 つ）
    pub last_note: Option<String>,
}

fn day_min(now: f64, offset_s: i64) -> (i64, u32) {
    let l = now.floor() as i64 + offset_s;
    (l.div_euclid(86_400), (l.rem_euclid(86_400) / 60) as u32)
}

impl Engine {
    pub fn new(rule: Rule) -> Self {
        let st = match &rule.kind {
            RuleKind::Seat { morning, .. } => {
                let mut s = SeatState::default();
                if let Some(p) = morning.as_ref().and_then(|m| m.state_file.as_ref()) {
                    s.morning_day = std::fs::read_to_string(p)
                        .ok()
                        .and_then(|t| t.trim().parse().ok());
                }
                St::Seat(s)
            }
            RuleKind::TempLow { .. } | RuleKind::Threshold { .. } => St::Temp(TempState::default()),
            RuleKind::PressureChange { .. } => St::Press(PressState::default()),
            RuleKind::Dark { .. } => St::Dark(None),
        };
        Self {
            rule,
            st,
            last_note: None,
        }
    }

    /// このルールが見る entity（本体の entity と、朝の一言に添える値）。
    pub fn watches(&self, e: &str) -> bool {
        if self.rule.entity == e {
            return true;
        }
        if self.phone_entity() == Some(e) || self.dark_entity() == Some(e) {
            return true;
        }
        matches!(&self.rule.kind, RuleKind::Seat { morning: Some(m), .. }
            if m.temp_entity.as_deref() == Some(e) || m.co2_entity.as_deref() == Some(e))
    }

    fn dark_entity(&self) -> Option<&str> {
        match &self.rule.kind {
            RuleKind::Seat { dark: Some(d), .. } => Some(d.0.as_str()),
            _ => None,
        }
    }

    fn phone_entity(&self) -> Option<&str> {
        match &self.rule.kind {
            RuleKind::Seat { ret: Some(r), .. } => r.phone_entity.as_deref(),
            _ => None,
        }
    }

    fn kind_name(&self) -> &'static str {
        match &self.rule.kind {
            RuleKind::Seat { .. } => "seat",
            RuleKind::TempLow { .. } => "temp_low",
            RuleKind::Threshold { kind, .. } => kind,
            RuleKind::PressureChange { .. } => "pressure_change",
            RuleKind::Dark { .. } => "context",
        }
    }

    fn fire(&self, value: String) -> Fire {
        Fire {
            rule: self.rule.name.clone(),
            kind: self.kind_name(),
            entity: self.rule.entity.clone(),
            fallback: self.rule.fallback.replace("{value}", &value),
            value,
            prompt: self.rule.prompt.clone(),
            priority: self.rule.priority.clone(),
        }
    }

    fn fire_say(&self, kind: &'static str, say: &Say, value: String, fallback: String) -> Fire {
        Fire {
            rule: self.rule.name.clone(),
            kind,
            entity: self.rule.entity.clone(),
            value,
            prompt: say.prompt.clone(),
            fallback,
            priority: say.priority.clone(),
        }
    }

    /// r38: 朝の一言を本体へ渡せなかった（ソケットにつながらない）ときに「今日は済み」を取り消す。
    /// 本体が受け取った後に上限・TTL などで捨てた場合は ha-bridge には分からないので、取り消さない
    pub fn morning_undo(&mut self, now: f64) {
        if let (
            St::Seat(s),
            RuleKind::Seat {
                morning: Some(m), ..
            },
        ) = (&mut self.st, &self.rule.kind)
        {
            if s.morning_day == Some(day_min(now, m.offset_s).0) {
                s.morning_day = None;
                if let Some(p) = &m.state_file {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }

    /// このルールの entity の読み（測りもののルールは `read_measure`）
    fn read(&self, state: &str) -> Reading {
        match self.st {
            St::Temp(_) | St::Press(_) => read_measure(state),
            _ => read_state(state),
        }
    }

    /// 他の entity の値（朝の一言に添える室温・CO2。r98: おかえりの iPhone）。
    fn observe(&mut self, entity: &str, state: &str, now: f64) {
        if let (St::Seat(s), RuleKind::Seat { dark: Some(d), .. }) = (&mut self.st, &self.rule.kind)
        {
            if d.0 == entity {
                if let Some(dk) = is_dark(read_state(state), d.1) {
                    if s.dark == Some(true) && !dk {
                        s.bright_edge = true;
                    }
                    s.dark = Some(dk);
                }
                return;
            }
        }
        if self.phone_entity() == Some(entity) {
            if let St::Seat(s) = &mut self.st {
                s.phone.see(state, now);
            }
            return;
        }
        if let St::Seat(s) = &mut self.st {
            // 読めない値（0 も）になったら、前の値も添えない
            s.seen.retain(|(e, _, _)| e != entity);
            if let Reading::Num(v) = read_measure(state) {
                s.seen.push((entity.to_string(), v, now));
            }
        }
    }

    /// `prime` に、HA がその値を最後に受けた時刻（`last_reported`。分からなければ None）を添えたもの。
    /// 測りもの（このルールの気温・湿度・CO2・気圧、朝の一言の室温・CO2）が `STALE_S` より古ければ読めない値として渡す
    pub fn prime_at(
        &mut self,
        entity: &str,
        state: &str,
        reported: Option<f64>,
        now: f64,
    ) -> Option<Fire> {
        let measure = if self.rule.entity == entity {
            matches!(self.st, St::Temp(_) | St::Press(_))
        } else {
            matches!(&self.rule.kind, RuleKind::Seat { morning: Some(m), .. }
                if m.temp_entity.as_deref() == Some(entity) || m.co2_entity.as_deref() == Some(entity))
        };
        match reported {
            Some(at) if measure && now - at > STALE_S => {
                self.last_note = Some(format!(
                    "{entity} の値が {} 時間前のままなので、読めない値とみなす",
                    ((now - at) / 3600.0) as i64
                ));
                self.prime(entity, "unavailable", now)
            }
            Some(at) if measure && self.rule.entity != entity => {
                self.observe(entity, state, at.min(now));
                None
            }
            _ => self.prime(entity, state, now),
        }
    }

    /// 初期状態（get_states。つなぎ直しの後も）。話す知らせは出さない（出すのは暗さの "context" だけ）。
    pub fn prime(&mut self, entity: &str, state: &str, now: f64) -> Option<Fire> {
        if self.rule.entity != entity {
            self.observe(entity, state, now);
            return None;
        }
        let r = self.read(state);
        match &mut self.st {
            St::Seat(s) => {
                let was_on = s.primed && s.stable_on;
                s.primed = true;
                s.pending_since = None;
                match r {
                    Reading::On => {
                        if !was_on {
                            s.on_in_dark = s.dark == Some(true);
                            s.sit_start = (!s.on_in_dark).then_some(now);
                            s.next_sit = now + sit_after(&self.rule.kind);
                        }
                        s.stable_on = true;
                        s.off_since = None;
                    }
                    Reading::Off => {
                        if was_on {
                            s.off_since = Some(now);
                        }
                        s.stable_on = false;
                    }
                    _ => {}
                }
                None
            }
            St::Temp(t) => {
                if let Reading::Num(v) = r {
                    let (at, margin, above) = thr(&self.rule.kind);
                    if !t.primed {
                        t.armed = !crossed(v, at, above);
                    } else if rearmed(v, at, margin, above) {
                        // つなぎ直しの初期化: 武装は戻りの余裕を越えたときだけ（ヒステリシスを崩さない）
                        t.armed = true;
                    } else if crossed(v, at, above) {
                        t.armed = false;
                    }
                    t.last_value = Some(v);
                    t.primed = true;
                }
                // 読めない値（0・古い値も）なら、最初に届いた数で初期化する
                None
            }
            St::Press(p) => {
                if let Reading::Num(v) = r {
                    p.hist.push((now, v));
                }
                None
            }
            St::Dark(d) => {
                let RuleKind::Dark { lux_below } = self.rule.kind else {
                    return None;
                };
                let dark = is_dark(r, lux_below)?;
                *d = Some(dark);
                Some(self.fire(if dark { "dark" } else { "bright" }.into()))
            }
        }
    }

    /// 新しい state（state_changed）。出すなら Fire。
    pub fn update_entity(&mut self, entity: &str, state: &str, now: f64) -> Option<Fire> {
        if self.rule.entity != entity {
            self.observe(entity, state, now);
            return None;
        }
        self.update(state, now)
    }

    /// 新しい state（このルールの entity）。出すなら Fire。
    pub fn update(&mut self, state: &str, now: f64) -> Option<Fire> {
        let r = self.read(state);
        self.last_note = None;
        match (&mut self.st, self.rule.kind.clone()) {
            (St::Seat(s), RuleKind::Seat { .. }) => {
                if !s.primed {
                    // get_states より先に来た: 初期状態として扱う
                    s.primed = true;
                    s.stable_on = r == Reading::On;
                    return None;
                }
                match r {
                    Reading::On => {
                        if !s.stable_on && s.pending_since.is_none() {
                            s.pending_since = Some(now);
                        }
                    }
                    Reading::Off => {
                        if s.pending_since.take().is_some() {
                            self.last_note =
                                Some("debounce の間に off に戻った（ちらつき）".into());
                        }
                        if s.stable_on {
                            s.off_since = Some(now);
                        }
                        s.stable_on = false;
                    }
                    _ => self.last_note = Some("値が unavailable/unknown なので変えない".into()),
                }
                None
            }
            (St::Temp(t), k) => {
                let (at, margin, above) = thr(&k);
                let cooldown_s = match k {
                    RuleKind::TempLow { cooldown_s, .. }
                    | RuleKind::Threshold { cooldown_s, .. } => cooldown_s,
                    _ => 0.0,
                };
                let Reading::Num(v) = r else {
                    self.last_note = Some("値が数でない（unavailable/unknown・0）ので変えない".into());
                    return None;
                };
                if !t.primed {
                    t.primed = true;
                    t.armed = !crossed(v, at, above);
                    t.last_value = Some(v);
                    return None;
                }
                t.last_value = Some(v);
                if !t.armed {
                    if rearmed(v, at, margin, above) {
                        t.armed = true;
                        self.last_note = Some(format!("{v} で再武装した"));
                    } else if crossed(v, at, above) {
                        self.last_note = Some(if above {
                            "同じ超えの続き（再武装の前）なので黙る".into()
                        } else {
                            "同じ下がりの続き（再武装の前）なので黙る".into()
                        });
                    }
                    return None;
                }
                if crossed(v, at, above) {
                    if let Some(l) = t.last_fire {
                        if now - l < cooldown_s {
                            self.last_note = Some("冷却時間の中なので黙る".into());
                            return None;
                        }
                    }
                    t.armed = false;
                    t.last_fire = Some(now);
                    return Some(self.fire(fmt_num(v)));
                }
                None
            }
            (
                St::Press(p),
                RuleKind::PressureChange {
                    window_s,
                    delta,
                    cooldown_s,
                },
            ) => {
                let Reading::Num(v) = r else {
                    self.last_note = Some("値が数でない（unavailable/unknown・0）ので変えない".into());
                    return None;
                };
                p.hist.retain(|(t, _)| now - t <= window_s);
                let lo = p.hist.iter().map(|x| x.1).fold(f64::INFINITY, f64::min);
                let hi = p.hist.iter().map(|x| x.1).fold(f64::NEG_INFINITY, f64::max);
                p.hist.push((now, v));
                let (up, down) = (v - lo, hi - v);
                if up < delta && down < delta {
                    return None;
                }
                if let Some(l) = p.last_fire {
                    if now - l < cooldown_s {
                        self.last_note = Some("気圧: 冷却時間の中なので黙る".into());
                        return None;
                    }
                }
                p.last_fire = Some(now);
                // 同じ変化で続けて出さないように、履歴は今の値から数え直す
                p.hist = vec![(now, v)];
                let (dir, d) = if up >= down {
                    ("上がった", up)
                } else {
                    ("下がった", down)
                };
                // r41: LLM へは数字と単位を同じ文字列で渡す（「4.5」だけだと単位を落とす）。向きの語は今までどおり先頭。
                // 決めた言い方の {value} は数のまま（「4.5ヘクトパスカル下がった」）。
                let value = format!(
                    "{}{}ヘクトパスカル",
                    if up >= down { "上昇" } else { "下降" },
                    fmt_num(d)
                );
                let mut f = self.fire(value);
                f.fallback = self
                    .rule
                    .fallback
                    .replace("{value}", &fmt_num(d))
                    .replace("{dir}", dir);
                Some(f)
            }
            (St::Dark(d), RuleKind::Dark { lux_below }) => {
                let dark = is_dark(r, lux_below)?;
                if *d == Some(dark) {
                    return None;
                }
                *d = Some(dark);
                Some(self.fire(if dark { "dark" } else { "bright" }.into()))
            }
            _ => None,
        }
    }

    /// 時間が進んだ（debounce・座りっぱなしを見る）。出すなら Fire。
    pub fn tick(&mut self, now: f64) -> Option<Fire> {
        let (
            St::Seat(s),
            RuleKind::Seat {
                debounce_s,
                min_interval_s,
                min_away_s,
                ret,
                morning,
                sit,
                ..
            },
        ) = (&mut self.st, self.rule.kind.clone())
        else {
            return None;
        };
        let dark_now = s.dark == Some(true);
        // r105: 暗い間は座りっぱなしを数えない。明るくなったら、そこから数える
        if dark_now {
            s.sit_start = None;
        }
        if std::mem::take(&mut s.bright_edge) && s.stable_on && s.pending_since.is_none() {
            if let Some(sc) = &sit {
                if s.sit_start.is_none() {
                    s.sit_start = Some(now);
                    s.next_sit = now + sc.after_s;
                }
            }
            if let Some(m) = &morning {
                let (day, min) = day_min(now, m.offset_s);
                if s.on_in_dark
                    && min >= m.start_min
                    && min < m.end_min
                    && s.morning_day != Some(day)
                {
                    s.on_in_dark = false;
                    let (value, fb) = morning_mark(s, m, day, now);
                    self.last_note =
                        Some("暗いうちに座り始め、朝の時間帯に明るくなったので朝の一言".into());
                    return Some(self.fire_say("morning", &m.say, value, fb));
                }
            }
            s.on_in_dark = false;
        }
        // 座りっぱなし: 離れて away_debounce_s を過ぎたら解除
        if let (Some(sc), Some(off)) = (&sit, s.off_since) {
            if !s.stable_on && now - off > sc.away_debounce_s {
                s.sit_start = None;
            }
        }
        if let Some(since) = s.pending_since {
            if now - since < debounce_s {
                return None;
            }
            s.pending_since = None;
            s.stable_on = true;
            let away = s.off_since.take().map(|o| since - o);
            let short = sit
                .as_ref()
                .is_some_and(|sc| away.is_some_and(|a| a <= sc.away_debounce_s));
            // r105: 暗い間に始まった "on" か（短い離席から戻っただけなら前のまま）
            if !(short && s.on_in_dark) {
                s.on_in_dark = dark_now;
            }
            if let Some(sc) = &sit {
                let keep = (s.sit_start.is_some() || dark_now) && short;
                if !keep {
                    s.sit_start = (!dark_now).then_some(since);
                    s.next_sit = since + sc.after_s;
                } else {
                    // 離席の debounce 以内に戻った: 座り続けとみなし、何も出さない
                    self.last_note = Some("短い離席なので座り続けとみなす".into());
                    return None;
                }
            }
            // 1 回の "on" で出すのは 1 つまで: 朝の一言 → おかえり → 従来の座席
            if let Some(m) = &morning {
                let (day, min) = day_min(now, m.offset_s);
                let woke = away.map_or(m.unknown_away_ok, |a| a >= m.min_away_s);
                if min >= m.start_min && min < m.end_min && s.morning_day != Some(day) && !woke {
                    self.last_note = Some(match away {
                        Some(a) => format!(
                            "朝の時間帯だが離席 {:.0} 分（{:.0} 分未満）なので起床とみなさない",
                            a / 60.0,
                            m.min_away_s / 60.0
                        ),
                        None => "朝の時間帯だが離席の長さが分からないので起床とみなさない".into(),
                    });
                }
                if min >= m.start_min
                    && min < m.end_min
                    && s.morning_day != Some(day)
                    && woke
                    && dark_now
                {
                    // r105: 暗いまま座った（夜中の人感の誤り・まだ寝ている）。明るくなるまで待つ
                    self.last_note =
                        Some("朝の時間帯だが部屋が暗いので、明るくなるまで朝の一言を待つ".into());
                    return None;
                }
                if min >= m.start_min && min < m.end_min && s.morning_day != Some(day) && woke {
                    let (value, fb) = morning_mark(s, m, day, now);
                    return Some(self.fire_say("morning", &m.say, value, fb));
                }
            }
            if let (Some(rc), Some(a)) = (&ret, away) {
                let out_ok = match &rc.phone_entity {
                    None => true,
                    Some(_) => {
                        let out = s.phone.out_within(since - a, since);
                        let ok = s.phone.home == Some(true) && out >= rc.phone_out_s;
                        if a >= rc.after_s && !ok {
                            self.last_note = Some(match s.phone.home {
                                None => "iPhone の場所が分からないので、おかえりにしない".into(),
                                Some(false) => "iPhone がまだ家の外なので、おかえりにしない".into(),
                                Some(true) => format!(
                                    "離れている間の iPhone の外出が {:.0} 秒（{:.0} 秒未満）なので、家の中の離席とみなす",
                                    out, rc.phone_out_s
                                ),
                            });
                        }
                        ok
                    }
                };
                if a >= rc.after_s && out_ok {
                    s.last_fire = Some(now);
                    // 決めた言い方の {value} は分の数のまま。LLM へ渡す値だけ単位付き。
                    let n = minute_count(a);
                    let fb = rc.say.fallback.replace("{value}", &n.to_string());
                    return Some(self.fire_say("return", &rc.say, minutes_for_llm(n), fb));
                }
            }
            if let Some(a) = away {
                if a < min_away_s {
                    self.last_note = Some(format!(
                        "離れていたのが {a:.0} 秒（{min_away_s:.0} 秒未満）なので、離席とみなさず黙る"
                    ));
                    return None;
                }
            }
            if let Some(l) = s.last_fire {
                if now - l < min_interval_s {
                    self.last_note = Some(format!(
                        "前に話してから {:.0} 秒（{min_interval_s:.0} 秒未満）なので黙る",
                        now - l
                    ));
                    return None;
                }
            }
            s.last_fire = Some(now);
            return Some(self.fire("on".into()));
        }
        if let (Some(sc), Some(st0)) = (&sit, s.sit_start) {
            if s.stable_on && now >= s.next_sit {
                s.next_sit = now.max(s.next_sit) + sc.repeat_s;
                let n = minute_count(now - st0);
                let fb = sc.say.fallback.replace("{value}", &n.to_string());
                return Some(self.fire_say("sitting_long", &sc.say, minutes_for_llm(n), fb));
            }
        }
        None
    }
}

/// 朝の一言を出したことにして（日・状態ファイル）、渡す値と決めた言い方を作る
fn morning_mark(s: &mut SeatState, m: &Morning, day: i64, now: f64) -> (String, String) {
    s.morning_day = Some(day);
    s.last_fire = Some(now);
    if let Some(p) = &m.state_file {
        let _ = std::fs::write(p, format!("{day}\n"));
    }
    let mut parts = Vec::new();
    let get = |e: &Option<String>| {
        e.as_ref()
            .and_then(|e| s.seen.iter().find(|(x, _, _)| x == e))
            .filter(|x| now - x.2 <= STALE_S)
            .map(|x| x.1)
    };
    if let Some(t) = get(&m.temp_entity) {
        parts.push(format!("室温{}度", fmt_num(t)));
    }
    if let Some(c) = get(&m.co2_entity) {
        parts.push(format!("二酸化炭素{}ppm", c.round()));
    }
    let extra = if parts.is_empty() {
        String::new()
    } else {
        format!("今は{}だよ。", parts.join("、"))
    };
    let value = if parts.is_empty() {
        "値なし".to_string()
    } else {
        parts.join("、")
    };
    (value, m.say.fallback.replace("{extra}", &extra))
}

fn sit_after(k: &RuleKind) -> f64 {
    match k {
        RuleKind::Seat { sit: Some(s), .. } => s.after_s,
        _ => f64::INFINITY,
    }
}

/// しきい値（at、戻りの幅、上限か）
fn thr(k: &RuleKind) -> (f64, f64, bool) {
    match *k {
        RuleKind::TempLow {
            below,
            rearm_margin,
            ..
        } => (below, rearm_margin, false),
        RuleKind::Threshold {
            at,
            rearm_margin,
            above,
            ..
        } => (at, rearm_margin, above),
        _ => (0.0, 0.0, false),
    }
}
fn crossed(v: f64, at: f64, above: bool) -> bool {
    if above {
        v > at
    } else {
        v < at
    }
}
fn rearmed(v: f64, at: f64, margin: f64, above: bool) -> bool {
    if above {
        v < at - margin
    } else {
        v >= at + margin
    }
}
fn is_dark(r: Reading, lux_below: Option<f64>) -> Option<bool> {
    match (r, lux_below) {
        (Reading::On, None) => Some(false),
        (Reading::Off, None) => Some(true),
        (Reading::Num(v), Some(b)) => Some(v < b),
        _ => None,
    }
}

pub fn fmt_num(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

fn minute_count(seconds: f64) -> u64 {
    (seconds / 60.0).round().max(0.0) as u64
}

/// r41: LLM に渡す離席・着席の長さ。数字と「分」を同じ文字列にする。
/// 60 分未満は「25分」。60 分以上は「180分(3時間)」「95分(1時間35分)」。
pub fn minutes_for_llm(mins: u64) -> String {
    if mins < 60 {
        format!("{mins}分")
    } else {
        let h = mins / 60;
        let m = mins % 60;
        if m == 0 {
            format!("{mins}分({h}時間)")
        } else {
            format!("{mins}分({h}時間{m}分)")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seat() -> Engine {
        Engine::new(Rule {
            name: "seat".into(),
            entity: "binary_sensor.desk_seat".into(),
            kind: RuleKind::Seat {
                debounce_s: 2.0,
                min_interval_s: 1800.0,
                min_away_s: 0.0,
                ret: None,
                morning: None,
                sit: None,
                dark: None,
            },
            prompt: "座った人に声をかける".into(),
            fallback: "おかえり、座ったね。".into(),
            priority: "normal".into(),
        })
    }
    fn temp() -> Engine {
        Engine::new(Rule {
            name: "cold".into(),
            entity: "sensor.room_temp".into(),
            kind: RuleKind::TempLow {
                below: 18.0,
                rearm_margin: 1.0,
                cooldown_s: 600.0,
            },
            prompt: "部屋が冷えてきたと伝える".into(),
            fallback: "部屋が{value}度まで下がったよ。".into(),
            priority: "normal".into(),
        })
    }

    #[test]
    fn states_are_read_as_strings() {
        assert_eq!(read_state("on"), Reading::On);
        assert_eq!(read_state("17.5"), Reading::Num(17.5));
        assert_eq!(read_state("unavailable"), Reading::Unknown);
        assert_eq!(read_state("unknown"), Reading::Unknown);
        assert_eq!(read_state("NaN"), Reading::Unknown);
        assert_eq!(read_state("abc"), Reading::Unknown);
    }

    #[test]
    fn seat_debounce_flicker_and_min_interval() {
        let mut e = seat();
        e.prime(&e.rule.entity.clone(), "off", 0.0);
        // ちらつき: 1 秒で off に戻る → 出さない
        assert_eq!(e.update("on", 0.0), None);
        assert_eq!(e.tick(1.0), None);
        assert_eq!(e.update("off", 1.0), None);
        assert_eq!(e.tick(5.0), None);
        // 2 秒続いた → 1 回
        e.update("on", 10.0);
        assert_eq!(e.tick(11.9), None);
        let f = e.tick(12.0).expect("座った");
        assert_eq!((f.kind, f.value.as_str()), ("seat", "on"));
        assert_eq!(e.tick(13.0), None, "続けては出さない");
        // 立って 10 分後に座る → 30 分未満なので黙る
        e.update("off", 100.0);
        e.update("on", 700.0);
        assert_eq!(e.tick(703.0), None);
        assert!(e.last_note.as_deref().unwrap().contains("未満"));
        // unavailable は変えない
        e.update("unavailable", 800.0);
        e.update("off", 900.0);
        // 31 分後に座る → 話す
        e.update("on", 12.0 + 1860.0);
        assert!(e.tick(12.0 + 1863.0).is_some());
    }

    #[test]
    fn seat_short_absence_is_not_leaving() {
        // r94: 人感センサーが座ったまま 88 秒「いない」にした実例（2026-11-09 0:23:54〜0:25:22）
        let mut e = seat();
        if let RuleKind::Seat { min_away_s, .. } = &mut e.rule.kind {
            *min_away_s = 300.0;
        }
        e.prime(&e.rule.entity.clone(), "on", 0.0);
        e.update("off", 10.0);
        e.update("on", 98.0);
        assert_eq!(e.tick(101.0), None, "88 秒は離席とみなさない");
        assert!(e.last_note.as_deref().unwrap().contains("離席とみなさず"));
        e.update("off", 200.0);
        e.update("on", 600.0);
        let f = e.tick(603.0).expect("400 秒離れて戻った");
        assert_eq!(f.kind, "seat");
    }

    #[test]
    fn seat_initial_on_does_not_speak() {
        let mut e = seat();
        e.prime(&e.rule.entity.clone(), "on", 0.0);
        assert_eq!(e.update("on", 0.0), None);
        assert_eq!(e.tick(10.0), None);
        e.update("off", 20.0);
        e.update("on", 30.0);
        assert!(e.tick(33.0).is_some());
    }

    #[test]
    fn temp_hysteresis_rearm_and_cooldown() {
        let mut e = temp();
        e.prime(&e.rule.entity.clone(), "19", 0.0);
        assert_eq!(e.update("18.2", 0.0), None);
        let f = e.update("17.5", 10.0).expect("下がった");
        assert_eq!(f.value, "17.5");
        assert_eq!(f.fallback, "部屋が17.5度まで下がったよ。");
        assert_eq!(e.update("17.3", 20.0), None, "同じ下がりは黙る");
        assert_eq!(
            e.update("18.5", 30.0),
            None,
            "18.5 は再武装の手前（19.0 未満）"
        );
        assert_eq!(e.update("17.8", 40.0), None);
        assert_eq!(e.update("19.0", 700.0), None, "19.0 で再武装");
        assert!(
            e.update("17.8", 710.0).is_some(),
            "再武装の後で冷却も過ぎたので話す"
        );
        // 冷却の中
        e.update("19.5", 720.0);
        assert_eq!(e.update("17.0", 730.0), None);
        assert!(e.last_note.as_deref().unwrap().contains("冷却"));
        assert_eq!(e.update("unknown", 740.0), None);
    }

    #[test]
    fn zero_reading_is_broken_sensor() {
        assert_eq!(read_measure("0"), Reading::Unknown);
        assert_eq!(read_measure("0.0"), Reading::Unknown);
        assert_eq!(read_measure("-0.5"), Reading::Num(-0.5));
        // 気温のルール: 0 は読めない値なので、武装も下がりも変えない
        let mut e = temp();
        e.prime(&e.rule.entity.clone(), "0", 0.0);
        assert_eq!(e.update("19.5", 10.0), None, "最初の数で初期化");
        assert_eq!(e.update("0", 20.0), None);
        assert!(e.last_note.as_deref().unwrap().contains("0"));
        assert!(e.update("17.5", 30.0).is_some(), "0 で武装は外れていない");
        // 朝の一言: 室温が 0 なら添えない。前の値も消える
        let mut e = seat_full(None);
        let day = 20_000.0 * 86_400.0;
        e.prime("seat", "off", day + 4.0 * H);
        e.prime("t", "17.5", day + 4.0 * H);
        e.update_entity("t", "0", day + 4.1 * H);
        e.update_entity("c", "820", day + 4.2 * H);
        let f = sit_down(&mut e, day + 8.0 * H).unwrap();
        assert_eq!(f.kind, "morning");
        assert_eq!(f.value, "二酸化炭素820ppm");
    }

    #[test]
    fn stale_values_not_used_for_morning() {
        let mut e = seat_full(None);
        let day = 20_000.0 * 86_400.0;
        e.prime("seat", "off", day + 4.0 * H);
        // 始めの値: CO2 は 1 時間前（使う）、室温は 10 時間前（読めない）
        e.prime_at("c", "739", Some(day + 3.0 * H), day + 4.0 * H);
        e.prime_at("t", "18.0", Some(day - 6.0 * H), day + 4.0 * H);
        assert!(e.last_note.take().unwrap().contains("10 時間前"));
        // 朝 8 時: CO2 は受けてから 5 時間なので添える
        let f = sit_down(&mut e, day + 8.0 * H).unwrap();
        assert_eq!(f.value, "二酸化炭素739ppm");
        // 次の日の朝: CO2 も古い（新しい値が来ていない）ので添えない
        e.update("off", day + 8.5 * H);
        let f = sit_down(&mut e, day + 32.0 * H).unwrap();
        assert_eq!((f.kind, f.value.as_str()), ("morning", "値なし"));
        // 座席の entity は古くても今までどおり
        let mut s = seat_full(None);
        s.prime_at("seat", "on", Some(0.0), day);
        assert!(s.last_note.is_none());
    }

    #[test]
    fn temp_initial_below_does_not_speak() {
        let mut e = temp();
        e.prime(&e.rule.entity.clone(), "17.0", 0.0);
        assert_eq!(e.update("16.5", 0.0), None);
        e.update("19.1", 10.0);
        assert!(e.update("17.9", 20.0).is_some());
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(fmt_num(18.0), "18");
        assert_eq!(fmt_num(17.46), "17.5");
        assert_eq!(minutes_for_llm(25), "25分");
        assert_eq!(minutes_for_llm(60), "60分(1時間)");
        assert_eq!(minutes_for_llm(95), "95分(1時間35分)");
        assert_eq!(minutes_for_llm(180), "180分(3時間)");
    }

    fn say(fb: &str) -> Say {
        Say {
            prompt: "p".into(),
            fallback: fb.into(),
            priority: "normal".into(),
        }
    }
    fn rule(entity: &str, kind: RuleKind) -> Engine {
        Engine::new(Rule {
            name: "r".into(),
            entity: entity.into(),
            kind,
            prompt: "p".into(),
            fallback: "{value}".into(),
            priority: "normal".into(),
        })
    }
    /// 全部入りの座席（時差 0。朝 07:00-11:00）
    fn seat_full(state_file: Option<String>) -> Engine {
        rule(
            "seat",
            RuleKind::Seat {
                debounce_s: 2.0,
                min_interval_s: 1800.0,
                min_away_s: 0.0,
                ret: Some(Return {
                    after_s: 600.0,
                    phone_entity: None,
                    phone_out_s: 600.0,
                    say: say("おかえり。"),
                }),
                morning: Some(Box::new(Morning {
                    start_min: 7 * 60,
                    end_min: 11 * 60,
                    offset_s: 0,
                    temp_entity: Some("t".into()),
                    co2_entity: Some("c".into()),
                    state_file,
                    min_away_s: 7200.0,
                    unknown_away_ok: true,
                    say: say("おはよう。{extra}"),
                })),
                sit: Some(Sit {
                    after_s: 5400.0,
                    repeat_s: 5400.0,
                    away_debounce_s: 120.0,
                    say: say("{value}分座ったね。"),
                }),
                dark: None,
            },
        )
    }
    const H: f64 = 3600.0;
    /// 座る（on → debounce を過ぎた tick）。出たもの
    fn sit_down(e: &mut Engine, t: f64) -> Option<Fire> {
        assert_eq!(e.update("on", t), None);
        e.tick(t + 2.5)
    }

    /// r98: おかえり（iPhone の外出つき。朝の一言・座りっぱなしなし）
    fn seat_phone() -> Engine {
        rule(
            "seat",
            RuleKind::Seat {
                debounce_s: 2.0,
                min_interval_s: 1800.0,
                min_away_s: 300.0,
                ret: Some(Return {
                    after_s: 600.0,
                    phone_entity: Some("person.me".into()),
                    phone_out_s: 600.0,
                    say: say("おかえり。"),
                }),
                morning: None,
                sit: None,
                dark: None,
            },
        )
    }

    #[test]
    fn return_needs_phone_outing() {
        let mut e = seat_phone();
        assert!(e.watches("person.me"));
        let t0 = 100_000.0;
        e.prime("seat", "on", t0);
        e.prime("person.me", "home", t0);
        // 家の中で 20 分席を外した: おかえりでなく従来の座席（最小間隔の中なので黙らず、初回なので "on"）
        e.update("off", t0 + 10.0);
        let f = sit_down(&mut e, t0 + 1210.0).expect("従来の座席");
        assert_eq!(f.kind, "seat");
        // 外出: 席を離れ、iPhone が 40 分外、戻って座る → おかえり
        let t1 = t0 + 3.0 * H;
        e.update("off", t1);
        e.update_entity("person.me", "not_home", t1 + 60.0);
        e.update_entity("person.me", "unavailable", t1 + 600.0);
        e.update_entity("person.me", "home", t1 + 60.0 + 2400.0);
        let f = sit_down(&mut e, t1 + 2600.0).expect("おかえり");
        assert_eq!((f.kind, f.fallback.as_str()), ("return", "おかえり。"));
        // 外出が短い（5 分）: 家の中の離席とみなし、従来の座席（前に話してから 30 分を過ぎているので話す）
        let t2 = t1 + 2.0 * H;
        e.update("off", t2);
        e.update_entity("person.me", "not_home", t2 + 60.0);
        e.update_entity("person.me", "home", t2 + 360.0);
        assert_eq!(sit_down(&mut e, t2 + 1200.0).unwrap().kind, "seat");
        assert!(e.last_note.as_deref().unwrap().contains("家の中"));
        // iPhone がまだ外（家族が座った・置き忘れなど）: おかえりにしない
        let t3 = t2 + 3.0 * H;
        e.update("off", t3);
        e.update_entity("person.me", "Work", t3 + 60.0);
        assert_eq!(sit_down(&mut e, t3 + 3600.0).unwrap().kind, "seat");
        // 座る前の外出は数えない（離れている間に重なった分だけ）
        let t4 = t3 + 2.0 * H;
        e.update_entity("person.me", "home", t4 - 60.0);
        e.update("off", t4);
        let t5 = t4 + 3.0 * H;
        assert_eq!(sit_down(&mut e, t5).unwrap().kind, "seat");
        // 家の中で短く（20 分以内に再び）離れた: 最小間隔の中なので黙る
        e.update("off", t5 + 600.0);
        assert_eq!(sit_down(&mut e, t5 + 1300.0), None);
    }

    #[test]
    fn return_phone_unknown_or_out_at_start() {
        // ha-bridge の起動時に iPhone が外 → その時点から外として数える
        let mut e = seat_phone();
        let t0 = 50_000.0;
        e.prime("seat", "on", t0);
        e.prime("person.me", "not_home", t0);
        e.update("off", t0 + 5.0);
        e.update_entity("person.me", "home", t0 + 1800.0);
        assert_eq!(sit_down(&mut e, t0 + 1900.0).unwrap().kind, "return");
        // iPhone の状態が一度も分からない: おかえりにしない（理由が残る）
        let mut e = seat_phone();
        e.prime("seat", "on", t0);
        e.update("off", t0 + 5.0);
        assert_eq!(e.update("on", t0 + 1900.0), None);
        let f = e.tick(t0 + 1902.5).unwrap();
        assert_eq!(f.kind, "seat");
    }

    #[test]
    fn co2_upper_limit_with_hysteresis() {
        let mut e = rule(
            "c",
            RuleKind::Threshold {
                kind: "co2",
                above: true,
                at: 1000.0,
                rearm_margin: 100.0,
                cooldown_s: 0.0,
            },
        );
        assert_eq!(e.prime("c", "1200", 0.0), None, "初期値が上でも話さない");
        assert_eq!(
            e.update("1300", 1.0),
            None,
            "初期値が上なので武装していない"
        );
        e.update("850", 2.0);
        let f = e.update("1050", 3.0).expect("上限を超えた");
        assert_eq!((f.kind, f.value.as_str()), ("co2", "1050"));
        assert_eq!(e.update("1100", 4.0), None);
        assert_eq!(e.update("950", 5.0), None, "900 未満でないので再待機しない");
        assert_eq!(
            e.update("1020", 6.0),
            None,
            "ヒステリシスの中の再超えは黙る"
        );
        e.update("899", 7.0);
        assert!(
            e.update("1001", 8.0).is_some(),
            "900 未満に戻った後の超えは話す"
        );
        assert_eq!(e.update("unavailable", 9.0), None);
    }

    #[test]
    fn humidity_low_with_margin() {
        let mut e = rule(
            "h",
            RuleKind::Threshold {
                kind: "humidity_low",
                above: false,
                at: 30.0,
                rearm_margin: 5.0,
                cooldown_s: 0.0,
            },
        );
        e.prime("h", "40", 0.0);
        let f = e.update("29", 1.0).expect("乾燥");
        assert_eq!(f.kind, "humidity_low");
        assert_eq!(e.update("33", 2.0), None);
        assert_eq!(e.update("28", 3.0), None, "35 に戻る前は黙る");
        e.update("35", 4.0);
        assert!(e.update("29.5", 5.0).is_some());
    }

    #[test]
    fn r152_temp_high_hysteresis_rearm_cooldown_and_unavailable() {
        let mut e = Engine::new(Rule {
            name: "hot".into(),
            entity: "sensor.room_temp".into(),
            kind: RuleKind::Threshold {
                kind: "temp_high",
                above: true,
                at: 28.0,
                rearm_margin: 1.0,
                cooldown_s: 3600.0,
            },
            prompt: "部屋が暑くなってきたことを伝える".into(),
            fallback: "室温が{value}度まで上がったよ、水分とって涼しくしよう。".into(),
            priority: "low".into(),
        });
        assert_eq!(e.prime("sensor.room_temp", "26.0", 0.0), None);
        assert_eq!(e.update("28.0", 10.0), None, "境界ちょうどは超えていない");
        let f = e.update("28.5", 20.0).expect("28 超えで 1 回");
        assert_eq!((f.kind, f.value.as_str()), ("temp_high", "28.5"));
        assert_eq!(
            f.fallback,
            "室温が28.5度まで上がったよ、水分とって涼しくしよう。"
        );
        assert_eq!(e.update("29.5", 30.0), None, "高い間は黙る");
        assert_eq!(e.update("27.5", 40.0), None, "27 未満でないので再武装しない");
        assert_eq!(e.update("28.5", 50.0), None, "再武装前の再超えは黙る");
        assert_eq!(e.update("unavailable", 60.0), None, "unavailable は無視");
        assert_eq!(e.update("26.9", 70.0), None, "27 未満で再武装");
        assert_eq!(e.update("28.5", 1000.0), None, "冷却 3600 秒の中は黙る");
        assert!(e.last_note.as_deref().unwrap().contains("冷却"));
        let f2 = e.update("28.5", 3620.0).expect("冷却後は話す");
        assert_eq!((f2.kind, f2.value.as_str()), ("temp_high", "28.5"));
    }

    #[test]
    fn r152_temp_high_initial_above_does_not_speak() {
        let mut e = rule(
            "sensor.room_temp",
            RuleKind::Threshold {
                kind: "temp_high",
                above: true,
                at: 28.0,
                rearm_margin: 1.0,
                cooldown_s: 3600.0,
            },
        );
        assert_eq!(e.prime("sensor.room_temp", "29.0", 0.0), None);
        assert_eq!(e.update("30.0", 10.0), None, "初期値が上なので黙る");
        assert_eq!(e.update("26.5", 20.0), None, "下がって再武装");
        assert!(e.update("28.5", 30.0).is_some());
    }

    #[test]
    fn pressure_change_in_window_both_ways() {
        let mut e = rule(
            "p",
            RuleKind::PressureChange {
                window_s: 3.0 * H,
                delta: 4.0,
                cooldown_s: 3.0 * H,
            },
        );
        e.rule.fallback = "{value}ヘクトパスカル{dir}".into();
        assert_eq!(e.prime("p", "1013", 0.0), None);
        assert_eq!(e.update("1011", H), None);
        let f = e.update("1009", 2.0 * H).expect("3 時間で 4 下がった");
        assert_eq!(f.value, "下降4ヘクトパスカル");
        assert_eq!(f.fallback, "4ヘクトパスカル下がった");
        assert_eq!(e.update("1004", 2.5 * H), None, "冷却の中");
        assert!(e.last_note.as_deref().unwrap().contains("冷却"));
        // 窓の外の古い値とは比べない（ゆっくりの変化は話さない）
        let mut e2 = rule(
            "p",
            RuleKind::PressureChange {
                window_s: 3.0 * H,
                delta: 4.0,
                cooldown_s: 0.0,
            },
        );
        e2.prime("p", "1000", 0.0);
        e2.update("1002", 2.0 * H);
        assert_eq!(
            e2.update("1004.5", 4.0 * H),
            None,
            "窓（3 時間）の中では 2.5"
        );
        let f = e2.update("1006.5", 4.5 * H).expect("上がり");
        assert_eq!(f.value, "上昇4.5ヘクトパスカル");
    }

    #[test]
    fn return_greeting_and_one_per_on() {
        let mut e = seat_full(None);
        let t0 = 13.0 * H; // 朝の時間帯の外
        e.prime("seat", "off", t0);
        assert_eq!(
            sit_down(&mut e, t0).unwrap().kind,
            "seat",
            "離れた長さが分からないので従来の座席"
        );
        e.update("off", t0 + 100.0);
        // 5 分で戻る: return でなく従来の座席（30 分未満なので黙る）
        assert_eq!(sit_down(&mut e, t0 + 400.0), None);
        e.update("off", t0 + 500.0);
        // 15 分離れて戻る: おかえり（最小間隔 30 分は使わない）。1 回だけ
        let f = sit_down(&mut e, t0 + 1400.0).unwrap();
        assert_eq!((f.kind, f.value.as_str()), ("return", "15分"));
        assert_eq!(f.fallback, "おかえり。");
        assert_eq!(e.tick(t0 + 1410.0), None);
        // おかえりで最後の時刻も更新: すぐ短く離れて戻っても従来の座席は黙る
        e.update("off", t0 + 1500.0);
        assert_eq!(sit_down(&mut e, t0 + 1560.0), None);
    }

    #[test]
    fn morning_first_on_once_a_day_with_values() {
        let dir = std::env::temp_dir().join(format!("r37-morning-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sf = dir.join("state").to_string_lossy().to_string();
        let _ = std::fs::remove_file(&sf);
        let mut e = seat_full(Some(sf.clone()));
        let day = 20_000.0 * 86_400.0;
        e.prime("seat", "off", day + 4.0 * H);
        e.prime("t", "17.5", day + 4.0 * H);
        // 06:30 の座席 → 朝の時間帯の前なので従来の座席
        assert_eq!(sit_down(&mut e, day + 5.0 * H).unwrap().kind, "seat");
        e.update_entity("c", "820", day + 6.6 * H);
        e.update("off", day + 5.5 * H);
        // 08:00（離れて 150 分）→ おかえりより朝の一言が先。1 つだけ
        let f = sit_down(&mut e, day + 8.0 * H).unwrap();
        assert_eq!(f.kind, "morning");
        assert_eq!(f.value, "室温17.5度、二酸化炭素820ppm");
        assert_eq!(
            f.fallback,
            "おはよう。今は室温17.5度、二酸化炭素820ppmだよ。"
        );
        assert_eq!(std::fs::read_to_string(&sf).unwrap().trim(), "20000");
        e.update("off", day + 8.5 * H);
        // 同じ日の 2 回目の朝の座席 → 朝の一言は出ない（おかえり）
        assert_eq!(sit_down(&mut e, day + 9.0 * H).unwrap().kind, "return");
        // 起動し直しても状態ファイルで同じ日は出さない
        let mut e2 = seat_full(Some(sf.clone()));
        e2.prime("seat", "off", day + 9.5 * H);
        assert_ne!(
            sit_down(&mut e2, day + 10.0 * H).map(|f| f.kind),
            Some("morning")
        );
        // 次の日の朝は出る。値が分からなければ添えない
        let mut e3 = seat_full(None);
        e3.prime("seat", "off", day + 86_400.0 + 7.0 * H);
        let f = sit_down(&mut e3, day + 86_400.0 + 7.5 * H).unwrap();
        assert_eq!(
            (f.kind, f.value.as_str(), f.fallback.as_str()),
            ("morning", "値なし", "おはよう。")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sitting_long_with_short_off_and_reset() {
        let mut e = seat_full(None);
        let t0 = 13.0 * H;
        e.prime("seat", "off", t0);
        sit_down(&mut e, t0);
        assert_eq!(e.tick(t0 + 80.0 * 60.0), None);
        // 60 秒だけ立つ（120 秒以内）→ 座り続け
        e.update("off", t0 + 85.0 * 60.0);
        e.tick(t0 + 85.5 * 60.0);
        assert_eq!(
            sit_down(&mut e, t0 + 86.0 * 60.0),
            None,
            "短い離席は座り続け（何も出さない）"
        );
        let f = e.tick(t0 + 90.0 * 60.0 + 3.0).expect("90 分");
        assert_eq!(
            (f.kind, f.value.as_str()),
            ("sitting_long", "90分(1時間30分)")
        );
        assert_eq!(f.fallback, "90分座ったね。");
        assert_eq!(e.tick(t0 + 100.0 * 60.0), None);
        assert_eq!(
            e.tick(t0 + 180.0 * 60.0 + 3.0).unwrap().value,
            "180分(3時間)",
            "次の 90 分後"
        );
        // 5 分立つ → 解除。戻ってから 90 分まで出ない
        e.update("off", t0 + 190.0 * 60.0);
        e.tick(t0 + 195.0 * 60.0);
        e.update("on", t0 + 195.0 * 60.0);
        e.tick(t0 + 195.0 * 60.0 + 2.5);
        assert_eq!(e.tick(t0 + 270.0 * 60.0), None);
        assert_eq!(
            e.tick(t0 + 285.0 * 60.0 + 3.0).unwrap().kind,
            "sitting_long"
        );
        // 初めから座っていた（get_states が on）: 起動から数える。つなぎ直しの on では数え直さない
        let mut e2 = seat_full(None);
        e2.prime("seat", "on", t0);
        e2.prime("seat", "on", t0 + 3000.0);
        assert_eq!(e2.tick(t0 + 5401.0).unwrap().kind, "sitting_long");
    }

    #[test]
    fn dark_is_context_and_sent_on_prime() {
        let mut e = rule("light", RuleKind::Dark { lux_below: None });
        let f = e
            .prime("light", "off", 0.0)
            .expect("初期状態でも暗さは渡す");
        assert_eq!((f.kind, f.value.as_str()), ("context", "dark"));
        assert_eq!(e.update("off", 1.0), None, "変わらなければ渡さない");
        assert_eq!(e.update("on", 2.0).unwrap().value, "bright");
        assert_eq!(e.update("unavailable", 3.0), None);
        let mut l = rule(
            "lux",
            RuleKind::Dark {
                lux_below: Some(30.0),
            },
        );
        assert_eq!(l.prime("lux", "120", 0.0).unwrap().value, "bright");
        assert_eq!(l.update("12", 1.0).unwrap().value, "dark");
    }

    /// r38: 朝 04:00-11:00・時差 +9 時間・起床とみなす離席 120 分
    fn seat_r38(unknown_ok: bool) -> Engine {
        let mut e = seat_full(None);
        if let RuleKind::Seat {
            morning: Some(m), ..
        } = &mut e.rule.kind
        {
            m.start_min = 4 * 60;
            m.offset_s = 9 * 3600;
            m.unknown_away_ok = unknown_ok;
        }
        e
    }
    /// 2026-11-05 の JST の時刻（時）→ UNIX 秒
    fn jst(h: f64) -> f64 {
        1_793_800_800.0 + 3600.0 + h * H
    }

    /// r105: 照度で暗さを見る座席（15 lx 未満で暗い）
    fn seat_dark() -> Engine {
        let mut e = seat_r38(true);
        if let RuleKind::Seat { dark, .. } = &mut e.rule.kind {
            *dark = Some(("lux".into(), Some(15.0)));
        }
        e
    }

    #[test]
    fn r105_dark_seat_waits_for_light_and_does_not_count_sitting() {
        // 2026-11-10 の再現: 03:35 に暗いまま「いる」になり、08:00 に電気がついた
        let mut e = seat_dark();
        assert!(e.watches("lux"));
        e.prime("seat", "off", jst(0.0));
        e.prime("lux", "3", jst(0.0));
        assert_eq!(
            sit_down(&mut e, jst(3.6)).unwrap().kind,
            "seat",
            "時間帯の外は従来の座席（本体の夜間の無音で捨てる）"
        );
        // 暗い間は座りっぱなしを数えない（4 時間半たっても出ない）
        for k in 0..28 {
            let f = e.tick(jst(3.7) + k as f64 * 600.0);
            assert!(f.is_none(), "{k}: {f:?}");
        }
        // 朝の時間帯に明るくなった: そのとき朝の一言（1 回だけ）
        assert_eq!(e.update_entity("lux", "120", jst(8.0)), None);
        let f = e.tick(jst(8.0) + 1.0).expect("明るくなったら朝の一言");
        assert_eq!(f.kind, "morning");
        assert!(e.tick(jst(8.0) + 2.0).is_none());
        // 座りっぱなしは明るくなってから数える（90 分後）
        assert!(e.tick(jst(9.0)).is_none());
        assert_eq!(e.tick(jst(9.5) + 2.0).unwrap().kind, "sitting_long");
    }

    #[test]
    fn r105_sitting_down_in_the_dark_morning_waits_until_light() {
        let mut e = seat_dark();
        e.prime("seat", "off", jst(0.0));
        e.prime("lux", "3", jst(0.0));
        // 05:00 に暗いまま座る: 朝の一言は待つ
        assert_eq!(sit_down(&mut e, jst(5.0)), None);
        assert!(e.last_note.as_deref().unwrap().contains("暗い"));
        // 明るくなったら朝の一言
        e.update_entity("lux", "80", jst(6.5));
        assert_eq!(e.tick(jst(6.5) + 1.0).unwrap().kind, "morning");
        // 明るい朝に座ったら従来どおりすぐ朝の一言
        let mut b = seat_dark();
        b.prime("seat", "off", jst(0.0));
        b.prime("lux", "200", jst(0.0));
        assert_eq!(sit_down(&mut b, jst(7.0)).unwrap().kind, "morning");
        // 時間帯の外（夜）に明るくなっても朝の一言にしない
        let mut c = seat_dark();
        c.prime("seat", "off", jst(0.0));
        c.prime("lux", "3", jst(0.0));
        sit_down(&mut c, jst(1.0));
        c.update_entity("lux", "80", jst(2.0));
        assert!(c.tick(jst(2.0) + 1.0).is_none());
    }

    #[test]
    fn r38_morning_needs_long_away_in_widened_window() {
        let mut e = seat_r38(true);
        e.prime("seat", "off", jst(1.0));
        assert_eq!(
            sit_down(&mut e, jst(2.0)).unwrap().kind,
            "seat",
            "02:00 は時間帯の外（従来の座席。本体の夜間の無音で捨てる）"
        );
        e.update("off", jst(2.0) + 300.0);
        assert_eq!(
            sit_down(&mut e, jst(3.83)).unwrap().kind,
            "return",
            "03:50 も時間帯の外"
        );
        e.update("off", jst(4.0));
        let f = sit_down(&mut e, jst(4.25)).unwrap();
        assert_eq!(
            f.kind, "return",
            "04:15 は時間帯の中だが離席 15 分なので起床でない"
        );
        e.update("off", jst(4.33));
        assert!(e.tick(jst(4.34)).is_none());
        let f = sit_down(&mut e, jst(6.5)).unwrap();
        assert_eq!(
            f.kind, "morning",
            "離席 130 分の後の 06:30 は起床（07:00 前でも）"
        );
        e.update("off", jst(6.6));
        assert_eq!(
            sit_down(&mut e, jst(9.0)).unwrap().kind,
            "return",
            "1 日 1 回"
        );
        // 次の日（JST の日付）の 05:30 はまた朝
        e.update("off", jst(12.0));
        assert_eq!(sit_down(&mut e, jst(24.0 + 5.5)).unwrap().kind, "morning");
    }

    #[test]
    fn r38_unknown_away_and_sitting_through_dawn() {
        // 起動直後（離席の長さが分からない）: 既定は朝の一言にする。unknown_away_ok=false なら従来の座席
        let mut a = seat_r38(true);
        a.prime("seat", "off", jst(5.0));
        assert_eq!(sit_down(&mut a, jst(5.1)).unwrap().kind, "morning");
        let mut b = seat_r38(false);
        b.prime("seat", "off", jst(5.0));
        assert_eq!(sit_down(&mut b, jst(5.1)).unwrap().kind, "seat");
        assert!(b.last_note.is_none() || b.last_note.as_deref().unwrap().contains("分からない"));
        // 前日から座り続けて 04:00 を過ぎた: 座席 on の出来事が無いので朝の一言は出ない
        let mut c = seat_r38(true);
        c.prime("seat", "on", jst(3.0));
        for k in 0..30 {
            let f = c.tick(jst(4.0) + k as f64 * 600.0);
            assert!(f.is_none_or(|f| f.kind != "morning"));
        }
        // つなぎ直しの初期化（off）は離席の始まりをつなぎ直しの時刻にする（短く見積もる）
        let mut d = seat_r38(true);
        d.prime("seat", "off", jst(1.0));
        sit_down(&mut d, jst(1.0));
        d.prime("seat", "off", jst(5.0));
        assert_eq!(
            sit_down(&mut d, jst(5.5)).unwrap().kind,
            "return",
            "つなぎ直しから 30 分では起床でない"
        );
    }

    #[test]
    fn r38_morning_undo_when_not_delivered() {
        let mut e = seat_r38(true);
        e.prime("seat", "off", jst(5.0));
        assert_eq!(sit_down(&mut e, jst(5.5)).unwrap().kind, "morning");
        e.morning_undo(jst(5.5));
        e.update("off", jst(5.6));
        assert_eq!(
            sit_down(&mut e, jst(8.0)).unwrap().kind,
            "morning",
            "渡せなかったので取り消し、次の起床で出す"
        );
    }
}
