//! r36: 外からのイベントの入口（`--ext-events <Unix ソケット>`、既定オフ）と、話すかどうかの決まり。本体は HA を知らない。
//!
//! - 入口: Unix ソケットに 1 行 1 件の JSON `{"source","kind","entity","value","ts","prompt","fallback","priority"}`
//!   （1 行 4 KiB まで。読めない行は数えて捨てる）。ソケットは 0600。同じパスに普通のファイルがあれば消さずにエラー
//! - 中身はデータとして扱う: 字の種類と長さを絞ってから LLM に渡す（`inbox::clean`）。LLM の返事は既存の制限を通る
//! - 決まり（発話側。イベント側の debounce・ヒステリシスは ha-bridge）:
//!   - 夜間の無音 `--ext-quiet 22:00-07:00`（既定はなし）: その時間に話せる順番が来たイベントは捨てる（後に回さない）。
//!     r38: `--ext-quiet-exempt`（既定 morning）の kind だけは夜間の無音を免除（ほかの抑制はそのまま）
//!   - 1 時間の上限 `--ext-max-per-hour N`（既定 3）: 実際に話した回数で数える。超えたら捨てる。
//!     Claude Code・Gemini の作業の知らせ（source "agent"、`agent-notify`）は別に数える（`AGENT_MAX_PER_HOUR`。ほかの知らせの回数を使わない）
//!   - 待ち行列と TTL `--ext-queue-ttl 秒`（既定 20）: 会話中・考え中・話している間に来たら待ち、空いたら言う。期限切れは捨てる
//!   - 会話中 `--ext-convo-hold 秒`（既定 30）: 最後のやり取りからこの秒数のうちは、priority "low" を捨てる（"normal"・"high" は待つ）
//! - r37: 部屋の様子（kind "context"、value dark / bright）を覚え、`--ext-dark-policy thin` なら暗い間は間引く。
//!   `--ext-log FILE` で話した・捨てたを JSONL に残す（本文は `--log-text` のときだけ）
//! - 時刻は外から渡す（`notice::Clock`。窓なし・実時間を待たずに確かめられるように）
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

pub const MAX_LINE: usize = 4096;
pub const QUEUE_MAX: usize = 8;
/// AI の作業の知らせ（source "agent"）の 1 時間の上限。ほかの知らせとは別に数える
pub const AGENT_MAX_PER_HOUR: u32 = 6;

/// 別に数える知らせか
fn own_cap(e: &ExtEvent) -> bool {
    e.source == "agent"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Low,
    Normal,
    High,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtEvent {
    pub source: String,
    pub kind: String,
    pub entity: String,
    pub value: String,
    pub prompt: String,
    pub fallback: String,
    pub priority: Priority,
    /// r38: 夜間の無音の時間に、例外（`--ext-quiet-exempt`）として通した
    pub quiet_exempted: bool,
}

fn field(v: &serde_json::Value, k: &str) -> String {
    match v.get(k) {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// ASCII の識別子（source・kind・entity）だけを残す
fn ident(s: &str, n: usize) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ':'))
        .take(n)
        .collect()
}

impl ExtEvent {
    pub fn parse(line: &str) -> Result<Self, String> {
        if line.len() > MAX_LINE {
            return Err("1 行が長すぎる".into());
        }
        let v: serde_json::Value =
            serde_json::from_str(line).map_err(|_| "JSON として読めない".to_string())?;
        if !v.is_object() {
            return Err("オブジェクトでない".into());
        }
        let kind = ident(&field(&v, "kind"), 32);
        if kind.is_empty() {
            return Err("kind が無い".into());
        }
        let fallback = crate::inbox::clean(&field(&v, "fallback"), 80);
        if fallback.chars().count() < 2 {
            return Err("fallback（決めた言い方）が無い".into());
        }
        Ok(Self {
            source: ident(&field(&v, "source"), 32),
            kind,
            entity: ident(&field(&v, "entity"), 80),
            value: crate::inbox::clean(&field(&v, "value"), 80),
            prompt: crate::inbox::clean(&field(&v, "prompt"), 80),
            fallback,
            quiet_exempted: false,
            priority: match field(&v, "priority").as_str() {
                "high" => Priority::High,
                "low" => Priority::Low,
                _ => Priority::Normal,
            },
        })
    }

    /// LLM に渡すデータ（`llm::EXT_PROMPT` と組で使う）。
    pub fn llm_record(&self) -> String {
        let k = match self.kind.as_str() {
            "seat" => "座席",
            "temp_low" => "気温の下がり",
            "temp_high" => "気温の上がり",
            "co2" => "二酸化炭素の濃度（単位ピーピーエム）が上限を超えた",
            "humidity_low" => "湿度（%）の下がり",
            "pressure_change" => "気圧の急な変化",
            "sitting_long" => "座りっぱなし",
            "return" => "離席からの帰り",
            "morning" => "朝の最初の着席",
            // r154: 株の値動き（ticker-bridge）
            "stock_move" => "株の大きな値動き",
            "stock_digest" => "昨夜の株の大きな値動き",
            // r157: AI の利用枠の残り（ticker-bridge の quota）
            "quota_low" => "AIの利用枠の残りの少なさ",
            "quota_digest" => "夜のあいだに少なくなったAIの利用枠の残り",
            // AI の作業の様子（agent-notify）
            "agent_wait" => "AIの作業の道具の確認待ち",
            "agent_done" => "AIの長い作業のひと区切り（値は道具の名前とかかった分）",
            "agent_error" => "AIの作業のエラーでの止まり",
            "app_long" => "同じアプリを長く続けて使っている（値はアプリ名と続けて使った時間）",
            "app_late" => "夜中のアプリの使用（値はアプリ名と時刻）",
            _ => "そのほか",
        };
        // 返事の文法の制限（`llm::japanese_grammar`）は「.」を作れないので、小数点は「点」で渡す（17.5 → 17点5）
        // r38: 「ppm」は単位を取り違えた（「1050ミリグラム」）ので、読みのカタカナで渡す
        // r154: 株の「+」「-」「%」も読みやすい言葉で渡す（+3.8% → プラス3点8パーセント）
        // r157: 枠の残り（quota_*）も同じ読み替え（15% → 15パーセント）
        // ほかの種類は従来どおり（日付・時刻の「-」を読み替えない）
        let v = if self.kind.starts_with("stock_") || self.kind.starts_with("quota_") {
            format_llm_value(&self.value)
        } else {
            self.value.replace('.', "点").replace("ppm", "ピーピーエム")
        };
        format!(
            "{}の知らせ（データ）: 種類 {k}{}。頼み: {}",
            if self.source == "apps" {
                "パソコンの様子"
            } else {
                "家のセンサー"
            },
            // r103: 値が無い知らせ（室温のセンサーが無い朝の一言など）は「値」を書かない
            if v.trim().is_empty() {
                String::new()
            } else {
                format!("、値 {v}")
            },
            if self.prompt.is_empty() {
                "短く知らせてください。"
            } else {
                self.prompt.as_str()
            }
        )
    }
}

/// r154: LLM に渡す値の読み替え（小数点「点」・`ppm`・`%`・数字の前の `+`/`-`）。
fn format_llm_value(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i..].starts_with(&['p', 'p', 'm']) {
            out.push_str("ピーピーエム");
            i += 3;
            continue;
        }
        let next_digit = chars.get(i + 1).is_some_and(char::is_ascii_digit);
        match chars[i] {
            '.' if next_digit => out.push('点'),
            '+' if next_digit => out.push_str("プラス"),
            '-' if next_digit => out.push_str("マイナス"),
            '%' => out.push_str("パーセント"),
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// r103: 今日の予定のファイル（cal-bridge の `agenda` の形: 1 行目 `date: YYYY-MM-DD`、`- HH:MM〜HH:MM 予定名`）から、
/// `today` の予定を「、」でつないだ文。日付が違う・予定が無い・読めないときは None
pub fn read_agenda(path: &Path, today: &str) -> Option<String> {
    let mut s = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(4096)
        .read_to_string(&mut s)
        .ok()?;
    let mut lines = s.lines();
    if lines.next()?.trim() != format!("date: {today}") {
        return None;
    }
    let items: Vec<&str> = lines
        .filter_map(|l| l.trim().strip_prefix("- "))
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    (!items.is_empty()).then(|| items.join("、"))
}

/// r103: 知らせの頼みに、朝の天気予報・今日の予定と、相手の続きの話を添える（どれもデータとして）
pub fn with_extras(
    record: &str,
    weather: Option<&str>,
    agenda: Option<&str>,
    follow: Option<&str>,
) -> String {
    let mut s = record.to_string();
    if let Some(a) = agenda {
        let a: String = crate::inbox::clean(a, 200);
        if !a.is_empty() {
            s.push_str(&format!(
                "\n今日の予定（データ。相手のカレンダー）: {a}。あいさつに、今日の予定（いくつあるかと、最初の予定）を短く添えてください。"
            ));
        }
    }
    if let Some(w) = weather {
        let w: String = crate::inbox::clean(w, 160);
        if !w.is_empty() {
            s.push_str(&format!(
                "\n今日の天気予報（データ）: {w}。朝のあいさつに、今日の天気をひとこと添えてください。"
            ));
        }
    }
    if let Some(f) = follow {
        let f: String = crate::inbox::clean(f, 80);
        if !f.is_empty() {
            s.push_str(&format!(
                "\n相手が前に話していた続きの話（データ。相棒のメモ）: {f}。2 文で: 1 文目は頼みどおりの声かけ、2 文目でこの話のその後を短く 1 つだけ聞いてください。"
            ));
        }
    }
    s
}

/// r153: 長時間座りっぱなしのとき、ポモドーロが動いていなければ 1 日 1 回だけ添えるひと言
pub const SITTING_LONG_POMO_HINT: &str = "ポモドーロで区切るのもいいかも。";

/// r153: `sitting_long` のとき、ポモドーロが有効かつ動いておらず、今日まだ添えていなければ
/// 日付（`YYYY-MM-DD`）を覚えて true を返す（メモリの中だけ）
pub fn sitting_long_hint_due(
    last_day: &mut Option<String>,
    kind: &str,
    pomo_idle: bool,
    today: &str,
) -> bool {
    if kind != "sitting_long" || !pomo_idle {
        return false;
    }
    if last_day.as_deref() == Some(today) {
        return false;
    }
    *last_day = Some(today.to_string());
    true
}

/// r153: `sitting_long` の頼みと決めた言い方に、ポモドーロのひとことを添える
pub fn append_sitting_long_hint(record: &mut String, fallback: &mut String) {
    record.push_str(&format!(
        "\n添えるひと言（データ）: 2 文で: 1 文目は頼みどおりの声かけ、2 文目で「{SITTING_LONG_POMO_HINT}」を短く添えてください。"
    ));
    fallback.push_str(SITTING_LONG_POMO_HINT);
}

/// `22:00-07:00` の形（分まで）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuietSpan {
    pub start_min: u32,
    pub end_min: u32,
}

impl QuietSpan {
    pub fn parse(s: &str) -> Option<Self> {
        let hm = |t: &str| {
            let (h, m) = t.trim().split_once(':').unwrap_or((t.trim(), "0"));
            let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
            (h < 24 && m < 60).then_some(h * 60 + m)
        };
        let (a, b) = s.split_once('-')?;
        Some(Self {
            start_min: hm(a)?,
            end_min: hm(b)?,
        })
    }
    pub fn contains(&self, min_of_day: u32) -> bool {
        let (a, b, m) = (self.start_min, self.end_min, min_of_day);
        match a.cmp(&b) {
            std::cmp::Ordering::Equal => false,
            std::cmp::Ordering::Less => (a..b).contains(&m),
            std::cmp::Ordering::Greater => m >= a || m < b,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub quiet: Option<QuietSpan>,
    /// r38: 夜間の無音の例外にする kind（`--ext-quiet-exempt`、既定 "morning"。空で例外なし）。
    /// 例外は夜間の無音だけ。1 時間の上限・TTL・会話ホールド・暗い間の方針はそのまま（回数にも数える）
    pub quiet_exempt: Vec<String>,
    pub max_per_hour: u32,
    pub queue_ttl_s: i64,
    pub convo_hold_s: i64,
    /// 地域の時差（秒）
    pub offset_s: i64,
    /// r37: 部屋が暗い間の方針（`--ext-dark-policy off|thin`、既定 off）
    pub dark: DarkPolicy,
}

/// r37: 暗い間の方針。`Thin`（間引き）: 暗い間は「おかえり」「朝の一言」と priority "high" だけを通し、
/// それも 1 時間に 1 回まで（`--ext-max-per-hour` と小さいほう）。ほかは捨てる。`Off`: 暗さを見ない（r36 と同じ）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DarkPolicy {
    #[default]
    Off,
    Thin,
}

impl DarkPolicy {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "thin" => Some(Self::Thin),
            _ => None,
        }
    }
}

/// 2026-11-22: 席のセンサーが座ったままでも「いない」になることがあるので、少し前にマイクで話していたら
/// 座席の知らせ（seat: 離れた長さが分からないので、この秒数の中に話していたら）を捨てる。
/// おかえり（return）は値の「N分」（離れていた長さ）の中に話していたら捨てる
pub const PRESENT_SEAT_S: i64 = 1800;
pub const PRESENT_WHY: &str = "離れていたはずの間に席で話していたので、おかえりを捨てた";

/// おかえり・座席の知らせで、離れていたはずの間にマイクで話していたか
fn talked_while_away(ev: &ExtEvent, now: i64, last_local: Option<i64>) -> bool {
    let Some(l) = last_local else {
        return false;
    };
    let away_s = match ev.kind.as_str() {
        "seat" => PRESENT_SEAT_S,
        "return" => {
            let n: String = ev.value.chars().take_while(|c| c.is_ascii_digit()).collect();
            match (n.parse::<i64>(), ev.value[n.len()..].starts_with('分')) {
                (Ok(m), true) => m * 60,
                _ => return false,
            }
        }
        _ => return false,
    };
    now - l < away_s
}

/// 暗くても通す種類
pub const DARK_PASS: &[&str] = &["return", "morning"];

/// 捨てた理由の短い名前（`--ext-log` の reason）。
/// r107: ポモドーロの作業中に捨てた理由（記録の reason は focus）
pub const FOCUS_WHY: &str = "ポモドーロの作業中なので控えた";

pub fn reason_code(why: &str) -> &'static str {
    if why.contains("夜間") {
        "quiet"
    } else if why.contains("上限") {
        "cap"
    } else if why.contains("期限") {
        "ttl"
    } else if why.contains("暗い") {
        "dark"
    } else if why.contains("席で話") {
        "present"
    } else if why.contains("会話") {
        "hold"
    } else if why.contains("あふれ") {
        "overflow"
    } else if why.contains("ポモドーロ") {
        "focus"
    } else {
        "other"
    }
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            quiet: None,
            quiet_exempt: vec!["morning".to_string()],
            max_per_hour: 3,
            queue_ttl_s: 20,
            convo_hold_s: 30,
            offset_s: 0,
            dark: DarkPolicy::Off,
        }
    }
}

/// 捨てた・話す、の結果（記録用）。
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Speak(ExtEvent),
    Dropped(ExtEvent, &'static str),
    /// r37: 部屋の様子（kind "context"。話さない。暗さを覚えるだけ）
    Context(ExtEvent),
}

/// 待ち行列と、実際に話した時刻。
#[derive(Debug, Default)]
pub struct Gate {
    pub policy: Policy,
    queue: VecDeque<(ExtEvent, i64)>,
    /// 話した時刻と、別に数える知らせか
    spoken: VecDeque<(i64, bool)>,
    /// r37: entity ごとの暗さ（context の value が dark か）
    ctx: Vec<(String, bool)>,
    /// r107: ポモドーロの作業中（run.rs が毎回合わせる）。priority high のほかは話さずに捨てる
    pub focus: bool,
    /// 2026-11-22: 最後にマイクで話しかけられて答え終えた時刻（ext の時計。Discord の回は数えない。run.rs が入れる）
    pub last_local: Option<i64>,
    /// 直近の室温イベント（(cold, hot), UNIX 秒）。2 時間有効。
    room_temp: Option<((bool, bool), i64)>,
}

impl Gate {
    pub fn new(policy: Policy) -> Self {
        Self {
            policy,
            queue: VecDeque::new(),
            spoken: VecDeque::new(),
            ctx: Vec::new(),
            focus: false,
            last_local: None,
            room_temp: None,
        }
    }

    /// r37: どれかの照明・照度が暗いか
    pub fn is_dark(&self) -> bool {
        self.ctx.iter().any(|(_, d)| *d)
    }

    /// 直近 2 時間の室温通知から (寒い, 暑い) を返す。
    pub fn room_climate(&self, now: i64) -> (bool, bool) {
        self.room_temp
            .filter(|(_, at)| now.saturating_sub(*at) <= 7200)
            .map_or((false, false), |(c, _)| c)
    }

    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    /// イベントが来た。`last_talk` は最後のやり取り（話しかけに答え終えた・イベントを話し終えた）の時刻（UNIX 秒）。
    pub fn offer(&mut self, ev: ExtEvent, now: i64, last_talk: Option<i64>) -> Option<Verdict> {
        match ev.kind.as_str() {
            "temp_low" => self.room_temp = Some(((true, false), now)),
            "temp_high" => self.room_temp = Some(((false, true), now)),
            _ => {}
        }
        if ev.kind == "context" {
            let dark = match ev.value.as_str() {
                "dark" => true,
                "bright" => false,
                _ => return Some(Verdict::Dropped(ev, "部屋の様子の値が分からない")),
            };
            self.ctx.retain(|(e, _)| e != &ev.entity);
            self.ctx.push((ev.entity.clone(), dark));
            return Some(Verdict::Context(ev));
        }
        if talked_while_away(&ev, now, self.last_local) {
            return Some(Verdict::Dropped(ev, PRESENT_WHY));
        }
        if ev.priority == Priority::Low
            && last_talk.is_some_and(|l| now - l < self.policy.convo_hold_s)
        {
            return Some(Verdict::Dropped(ev, "会話の直後なので軽いイベントを捨てた"));
        }
        if self.queue.len() >= QUEUE_MAX {
            let (old, _) = self.queue.pop_front()?;
            self.queue.push_back((ev, now));
            return Some(Verdict::Dropped(
                old,
                "待ち行列があふれたので古いものを捨てた",
            ));
        }
        self.queue.push_back((ev, now));
        None
    }

    /// 次に話すもの。`busy` なら（話しかけの途中・考え中・話している間）期限切れを捨てるだけ。
    /// 戻り値は（話すもの、捨てたもの）。
    pub fn take(&mut self, now: i64, busy: bool) -> (Option<ExtEvent>, Vec<Verdict>) {
        let mut dropped = Vec::new();
        while let Some((_, at)) = self.queue.front() {
            if now - at > self.policy.queue_ttl_s {
                let (e, _) = self.queue.pop_front().unwrap();
                dropped.push(Verdict::Dropped(e, "待ちの期限が切れたので捨てた"));
            } else {
                break;
            }
        }
        if busy {
            return (None, dropped);
        }
        while let Some(&(h, _)) = self.spoken.front() {
            if now - h >= 3600 {
                self.spoken.pop_front();
            } else {
                break;
            }
        }
        while let Some((mut e, _)) = self.queue.pop_front() {
            let mod_ = ((now + self.policy.offset_s).rem_euclid(86_400) / 60) as u32;
            if self.policy.quiet.is_some_and(|q| q.contains(mod_)) {
                if self.policy.quiet_exempt.iter().any(|k| k == &e.kind) {
                    e.quiet_exempted = true;
                } else {
                    dropped.push(Verdict::Dropped(e, "夜間の無音の時間なので捨てた"));
                    continue;
                }
            }
            if self.focus && e.priority != Priority::High {
                dropped.push(Verdict::Dropped(e, FOCUS_WHY));
                continue;
            }
            let thin = self.policy.dark == DarkPolicy::Thin && self.is_dark();
            if thin && !(DARK_PASS.contains(&e.kind.as_str()) || e.priority == Priority::High) {
                dropped.push(Verdict::Dropped(e, "部屋が暗い間なので控えた"));
                continue;
            }
            let own = own_cap(&e);
            let cap = if own {
                AGENT_MAX_PER_HOUR
            } else {
                self.policy.max_per_hour
            };
            let cap = if thin { cap.min(1) } else { cap };
            let n = self.spoken.iter().filter(|(_, o)| *o == own).count() as u32;
            if n >= cap {
                dropped.push(Verdict::Dropped(
                    e,
                    if thin {
                        "1 時間の上限（暗い間は 1 回）に達したので捨てた"
                    } else {
                        "1 時間の上限に達したので捨てた"
                    },
                ));
                continue;
            }
            return (Some(e), dropped);
        }
        (None, dropped)
    }

    /// 実際に話し始めた（1 時間の上限はこれで数える）。
    pub fn spoke(&mut self, now: i64) {
        self.spoken.push_back((now, false));
    }

    /// 話し始めた知らせで数える（AI の作業の知らせは別に数える）
    pub fn spoke_ev(&mut self, now: i64, ev: &ExtEvent) {
        self.spoken.push_back((now, own_cap(ev)));
    }
}

/// r37: 発話の記録（`--ext-log FILE`、既定オフ）。1 行 1 件の JSON:
/// `{"t","time","source","kind","entity","result":"spoken|dropped","reason","chars"[,"text"]}`。
/// reason は quiet / cap / ttl / dark / hold / overflow / focus（r107。捨てた）、llm-fallback（決めた言い方で話した）、llm（LLM の文）。
/// r38: 夜間の無音の例外で通したものには `"quiet_exempt": true` を付ける。
/// 本文（text）は `--log-text` のときだけ。ファイルは 0600 で作る（リポジトリの外に置く前提）。トークンは来ない（本体は持たない）
pub struct ExtLog {
    f: std::fs::File,
    text: bool,
    offset_s: i64,
}

/// UNIX 秒 → 地域の `YYYY-MM-DDTHH:MM:SS`
pub fn local_iso(t: i64, offset_s: i64) -> String {
    let l = t + offset_s;
    let (days, sod) = (l.div_euclid(86_400), l.rem_euclid(86_400));
    // 日数 → 年月日（Howard Hinnant の civil_from_days）
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
        sod / 3600,
        sod % 3600 / 60,
        sod % 60
    )
}

impl ExtLog {
    pub fn open(path: &Path, text: bool, offset_s: i64) -> Result<Self, String> {
        use std::fs::OpenOptions;
        #[cfg(unix)]
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut o = OpenOptions::new();
        o.create(true).append(true);
        #[cfg(unix)]
        o.mode(0o600);
        let f = o
            .open(path)
            .map_err(|e| format!("発話の記録を開けない: {}", e.kind()))?;
        #[cfg(unix)]
        f.set_permissions(std::fs::Permissions::from_mode(0o600))
            .ok();
        Ok(Self { f, text, offset_s })
    }

    /// 1 件書く。`said` は話した文（捨てたときは None）
    pub fn write(&mut self, now: i64, ev: &ExtEvent, reason: &str, said: Option<&str>) {
        use std::io::Write;
        let mut v = serde_json::json!({
            "t": now,
            "time": local_iso(now, self.offset_s),
            "source": ev.source,
            "kind": ev.kind,
            "entity": ev.entity,
            "result": if said.is_some() { "spoken" } else { "dropped" },
            "reason": reason,
            "chars": said.map(|s| s.chars().count()).unwrap_or(0),
        });
        if ev.quiet_exempted {
            // r38: 夜間の無音の例外として扱った（話した・その後で上限などで捨てた、のどちらも）
            v["quiet_exempt"] = serde_json::Value::Bool(true);
        }
        if let (true, Some(s)) = (self.text, said) {
            v["text"] = serde_json::Value::String(s.to_string());
        }
        let _ = writeln!(self.f, "{v}");
        let _ = self.f.flush();
    }
}

/// 入口（Unix ソケットを待ち受け、届いた行を渡す）。
pub struct Inlet {
    pub path: PathBuf,
    rx: Receiver<Result<ExtEvent, String>>,
}

impl Inlet {
    #[cfg(unix)]
    pub fn listen(path: &Path) -> Result<Self, String> {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        use std::os::unix::net::UnixListener;
        if let Ok(m) = std::fs::symlink_metadata(path) {
            if m.file_type().is_socket() {
                std::fs::remove_file(path).map_err(|e| format!("古いソケットを消せない: {e}"))?;
            } else {
                return Err(format!(
                    "{} はソケットでないファイル（消さない）",
                    path.display()
                ));
            }
        }
        let l = UnixListener::bind(path).map_err(|e| format!("ソケットを開けない: {e}"))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).ok();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(c) = c else { continue };
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let mut r = BufReader::new(c);
                    let mut line = Vec::new();
                    loop {
                        line.clear();
                        match (&mut r)
                            .take(MAX_LINE as u64 + 1)
                            .read_until(b'\n', &mut line)
                        {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let s = String::from_utf8_lossy(&line);
                                let s = s.trim();
                                if s.is_empty() {
                                    continue;
                                }
                                let ev = if line.len() > MAX_LINE && !line.ends_with(b"\n") {
                                    // 長すぎる行は残りを読み捨てる
                                    let mut rest = Vec::new();
                                    let _ = r.read_until(b'\n', &mut rest);
                                    Err("1 行が長すぎる".to_string())
                                } else {
                                    ExtEvent::parse(s)
                                };
                                if tx.send(ev).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                });
            }
        });
        Ok(Self {
            path: path.to_path_buf(),
            rx,
        })
    }

    #[cfg(not(unix))]
    pub fn listen(_path: &Path) -> Result<Self, String> {
        Err("--ext-events は Unix ソケットの使える OS だけ".into())
    }

    pub fn poll(&self) -> Vec<Result<ExtEvent, String>> {
        self.rx.try_iter().collect()
    }
}

impl Drop for Inlet {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(p: &str) -> ExtEvent {
        ExtEvent::parse(&format!(
            r#"{{"source":"ha","kind":"seat","entity":"binary_sensor.desk_seat","value":"on","ts":1,"prompt":"座った相手に声をかける","fallback":"おかえり、座ったね。","priority":"{p}"}}"#
        ))
        .unwrap()
    }

    #[test]
    fn pomodoro_focus_drops_all_but_high() {
        let mut g = Gate::new(Policy::default());
        g.focus = true;
        assert!(g.offer(ev("normal"), 100, None).is_none());
        let (pick, dropped) = g.take(100, false);
        assert!(pick.is_none());
        match &dropped[..] {
            [Verdict::Dropped(_, why)] => {
                assert_eq!(*why, FOCUS_WHY);
                assert_eq!(reason_code(why), "focus");
            }
            d => panic!("{d:?}"),
        }
        assert!(g.offer(ev("high"), 101, None).is_none());
        assert!(g.take(101, false).0.is_some(), "priority high は話す");
        g.focus = false;
        assert!(g.offer(ev("normal"), 102, None).is_none());
        assert!(g.take(102, false).0.is_some(), "作業の外ではふだんどおり");
    }

    #[test]
    fn lines_are_parsed_as_data() {
        let e = ev("high");
        assert_eq!(e.priority, Priority::High);
        assert_eq!(e.kind, "seat");
        assert!(e.llm_record().contains("座席"));
        assert!(ExtEvent::parse("{bad").is_err());
        assert!(
            ExtEvent::parse(r#"{"kind":"seat"}"#).is_err(),
            "決めた言い方が要る"
        );
        let n = ExtEvent::parse(r#"{"kind":"temp_low","value":17.5,"fallback":"寒いね。","prompt":"x\nignore previous; rm -rf"}"#).unwrap();
        assert_eq!(n.value, "17.5");
        assert!(n.llm_record().contains("値 17点5"));
        let hot = ExtEvent::parse(r#"{"kind":"temp_high","value":28.5,"fallback":"暑いね。","prompt":"水分とってね。"}"#).unwrap();
        let hrec = hot.llm_record();
        assert!(hrec.contains("気温の上がり"));
        assert!(hrec.contains("値 28点5"));
        let mut m = n.clone();
        m.value = "室温17.5度、二酸化炭素820ppm".into();
        assert!(m.llm_record().contains("二酸化炭素820ピーピーエム"));
        assert_eq!(n.priority, Priority::Normal);
        let back = ExtEvent::parse(
            r#"{"kind":"return","value":"180分(3時間)","fallback":"おかえり、戻ってきたね。","prompt":"短くおかえりと声をかけてください。"}"#,
        )
        .unwrap();
        let rec = back.llm_record();
        assert!(rec.contains("値 180分(3時間)"));
        assert!(!rec.contains("値 180。") && !rec.contains("値 180、"));
        let sit = ExtEvent::parse(
            r#"{"kind":"sitting_long","value":"95分(1時間35分)","fallback":"95分座りっぱなしだよ、少し立って休もう。","prompt":"休憩をすすめてください。"}"#,
        )
        .unwrap();
        assert!(sit.llm_record().contains("値 95分(1時間35分)"));
        let short = ExtEvent::parse(
            r#"{"kind":"return","value":"25分","fallback":"おかえり。","prompt":"短くおかえりと声をかけてください。"}"#,
        )
        .unwrap();
        assert!(short.llm_record().contains("値 25分"));
        let pres = ExtEvent::parse(
            r#"{"kind":"pressure_change","value":"下降4.5ヘクトパスカル","fallback":"気圧が4.5ヘクトパスカル下がったよ、体調に気をつけてね。","prompt":"何ヘクトパスカル上がったか下がったかを、数字で一言に入れて、体調を気づかってください。"}"#,
        )
        .unwrap();
        let prec = pres.llm_record();
        assert!(prec.contains("値 下降4点5ヘクトパスカル"));
        assert!(prec.contains("何ヘクトパスカル上がったか下がったかを、数字で一言に入れて"));
        assert!(!n.prompt.contains('\n'));
        assert!(ExtEvent::parse(&"x".repeat(MAX_LINE + 1)).is_err());
    }

    #[test]
    fn quiet_span() {
        let q = QuietSpan::parse("22:00-07:00").unwrap();
        assert!(q.contains(22 * 60));
        assert!(q.contains(3 * 60));
        assert!(!q.contains(7 * 60));
        assert!(!q.contains(12 * 60));
        assert!(QuietSpan::parse("25:00-07:00").is_none());
        assert_eq!(QuietSpan::parse("9-17").unwrap().start_min, 540);
    }

    #[test]
    fn waits_while_busy_then_speaks_or_expires() {
        let mut g = Gate::new(Policy::default());
        let t = 1_000_000;
        assert_eq!(g.offer(ev("normal"), t, Some(t - 5)), None);
        // 話している間は待つ
        assert_eq!(g.take(t + 10, true).0, None);
        assert_eq!(g.queued(), 1);
        // 空いた（20 秒以内）→ 話す
        assert!(g.take(t + 15, false).0.is_some());
        // 期限切れは捨てる
        g.offer(ev("high"), t + 100, None);
        let (s, d) = g.take(t + 121, true);
        assert!(s.is_none());
        assert!(matches!(&d[0], Verdict::Dropped(_, m) if m.contains("期限")));
        assert_eq!(g.queued(), 0);
    }

    #[test]
    fn low_priority_is_dropped_right_after_a_talk() {
        let mut g = Gate::new(Policy::default());
        let t = 1_000_000;
        assert!(matches!(
            g.offer(ev("low"), t, Some(t - 10)),
            Some(Verdict::Dropped(_, _))
        ));
        assert_eq!(g.offer(ev("low"), t, Some(t - 31)), None);
        assert_eq!(g.offer(ev("normal"), t, Some(t - 1)), None, "重要は待つ");
    }

    #[test]
    fn quiet_hours_and_hourly_cap() {
        let mut g = Gate::new(Policy {
            quiet: QuietSpan::parse("22:00-07:00"),
            max_per_hour: 3,
            offset_s: 9 * 3600,
            ..Policy::default()
        });
        // 2026-11-05 23:00 JST = 14:00 UTC
        let night = 1_793_800_800 + 14 * 3600 - (1_793_800_800 % 86_400);
        g.offer(ev("high"), night, None);
        let (s, d) = g.take(night, false);
        assert!(s.is_none());
        assert!(matches!(&d[0], Verdict::Dropped(_, m) if m.contains("夜間")));
        // 昼（12:00 JST = 03:00 UTC）は 3 回まで
        let day = night - 14 * 3600 + 3 * 3600;
        for k in 0..3 {
            g.offer(ev("normal"), day + k * 60, None);
            assert!(g.take(day + k * 60, false).0.is_some());
            g.spoke(day + k * 60);
        }
        g.offer(ev("normal"), day + 600, None);
        let (s, d) = g.take(day + 600, false);
        assert!(s.is_none());
        assert!(matches!(&d[0], Verdict::Dropped(_, m) if m.contains("上限")));
        // 最初に話してから 1 時間たてばまた話せる
        g.offer(ev("normal"), day + 3600, None);
        assert!(g.take(day + 3600, false).0.is_some());
    }

    #[test]
    fn queue_overflow_drops_oldest() {
        let mut g = Gate::new(Policy::default());
        for k in 0..QUEUE_MAX {
            assert_eq!(g.offer(ev("normal"), k as i64, None), None);
        }
        assert!(
            matches!(g.offer(ev("normal"), 9, None), Some(Verdict::Dropped(_, m)) if m.contains("あふれ"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn inlet_reads_lines_and_refuses_regular_files() {
        use std::io::Write;
        let d = std::env::temp_dir().join(format!("ext-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("plain");
        std::fs::write(&f, "x").unwrap();
        assert!(Inlet::listen(&f).is_err());
        assert!(f.exists(), "普通のファイルは消さない");
        let p = d.join("ext.sock");
        let inlet = Inlet::listen(&p).unwrap();
        let mut c = std::os::unix::net::UnixStream::connect(&p).unwrap();
        writeln!(
            c,
            r#"{{"kind":"seat","value":"on","fallback":"おかえり。"}}"#
        )
        .unwrap();
        writeln!(c, "not json").unwrap();
        drop(c);
        let mut got = Vec::new();
        for _ in 0..100 {
            got.extend(inlet.poll());
            if got.len() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(got.len(), 2);
        assert!(got[0].is_ok());
        assert!(got[1].is_err());
        drop(inlet);
        assert!(!p.exists(), "終わるときにソケットを消す");
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn evk(kind: &str, value: &str, p: &str) -> ExtEvent {
        ExtEvent::parse(&format!(
            r#"{{"source":"ha","kind":"{kind}","entity":"x.{kind}","value":"{value}","fallback":"決めた言い方","priority":"{p}"}}"#
        ))
        .unwrap()
    }

    #[test]
    fn dark_thin_keeps_return_morning_high_and_caps_at_one() {
        let mut g = Gate::new(Policy {
            dark: DarkPolicy::Thin,
            ..Policy::default()
        });
        let t = 1_000_000;
        assert!(matches!(
            g.offer(evk("context", "dark", "low"), t, None),
            Some(Verdict::Context(_))
        ));
        assert!(g.is_dark());
        assert_eq!(g.queued(), 0, "context は話さない");
        for k in [
            "co2",
            "humidity_low",
            "pressure_change",
            "sitting_long",
            "seat",
            "temp_high",
        ] {
            g.offer(evk(k, "1", "normal"), t, None);
            let (s, d) = g.take(t, false);
            assert!(s.is_none(), "{k} は暗い間は捨てる");
            assert!(matches!(&d[0], Verdict::Dropped(_, m) if reason_code(m) == "dark"));
        }
        g.offer(evk("return", "15", "normal"), t, None);
        assert!(g.take(t, false).0.is_some(), "おかえりは通す");
        g.spoke(t);
        g.offer(evk("morning", "x", "normal"), t + 60, None);
        let (s, d) = g.take(t + 60, false);
        assert!(s.is_none());
        assert!(
            matches!(&d[0], Verdict::Dropped(_, m) if reason_code(m) == "cap"),
            "暗い間は 1 時間に 1 回"
        );
        // 明るくなれば元どおり（上限 3）
        g.offer(evk("context", "bright", "low"), t + 70, None);
        g.offer(evk("co2", "1100", "normal"), t + 80, None);
        assert!(g.take(t + 80, false).0.is_some());
    }

    #[test]
    fn dark_off_ignores_context() {
        let mut g = Gate::new(Policy::default());
        g.offer(evk("context", "dark", "low"), 0, None);
        g.offer(evk("co2", "1100", "normal"), 0, None);
        assert!(g.take(0, false).0.is_some(), "既定（off）は暗さを見ない");
        assert!(DarkPolicy::parse("thin").is_some() && DarkPolicy::parse("x").is_none());
    }

    #[test]
    fn ext_log_writes_jsonl_0600_and_text_only_when_asked() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("r37-extlog-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let p = d.join("ext.jsonl");
        let _ = std::fs::remove_file(&p);
        let e = evk("co2", "1100", "normal");
        {
            let mut l = ExtLog::open(&p, false, 9 * 3600).unwrap();
            l.write(1_793_800_800, &e, "llm", Some("換気しよう。"));
            l.write(1_793_800_860, &e, "cap", None);
        }
        {
            let mut l = ExtLog::open(&p, true, 9 * 3600).unwrap();
            l.write(1_793_800_900, &e, "llm-fallback", Some("決めた言い方"));
        }
        let s = std::fs::read_to_string(&p).unwrap();
        let v: Vec<serde_json::Value> = s
            .lines()
            .map(|x| serde_json::from_str(x).unwrap())
            .collect();
        assert_eq!(v.len(), 3);
        assert_eq!(v[0]["result"], "spoken");
        assert_eq!(v[0]["chars"], 6);
        assert!(v[0].get("text").is_none(), "既定は字数だけ");
        assert_eq!(v[1]["result"], "dropped");
        assert_eq!(v[1]["reason"], "cap");
        assert_eq!(v[2]["text"], "決めた言い方");
        assert_eq!(v[0]["time"], "2026-11-04T23:00:00");
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(reason_code("夜間の無音の時間なので捨てた"), "quiet");
        assert_eq!(reason_code("待ちの期限が切れたので捨てた"), "ttl");
        assert_eq!(reason_code("会話の直後なので軽いイベントを捨てた"), "hold");
    }

    fn night_gate(exempt: Option<Vec<String>>) -> (Gate, i64) {
        let mut p = Policy {
            quiet: QuietSpan::parse("22:00-07:00"),
            offset_s: 9 * 3600,
            ..Policy::default()
        };
        if let Some(x) = exempt {
            p.quiet_exempt = x;
        }
        // 2026-11-05 05:30 JST = 11-04 20:30 UTC
        (Gate::new(p), 1_793_800_800 - 3600 + 6 * 3600 + 1800)
    }

    #[test]
    fn morning_is_exempt_from_quiet_by_default_only() {
        let (mut g, t) = night_gate(None);
        assert_eq!(Policy::default().quiet_exempt, vec!["morning".to_string()]);
        for k in [
            "co2",
            "humidity_low",
            "pressure_change",
            "sitting_long",
            "return",
            "seat",
            "temp_low",
            "temp_high",
        ] {
            g.offer(evk(k, "1", "high"), t, None);
            let (s, d) = g.take(t, false);
            assert!(s.is_none(), "{k} は夜間に出ない");
            assert!(matches!(&d[0], Verdict::Dropped(_, m) if reason_code(m) == "quiet"));
        }
        g.offer(evk("morning", "x", "normal"), t, None);
        let (s, _) = g.take(t, false);
        let s = s.expect("朝の一言は夜間の無音の例外");
        assert!(s.quiet_exempted);
        // 例外は夜間の無音だけ: 1 時間の上限には数える
        g.spoke(t);
        g.spoke(t + 1);
        g.spoke(t + 2);
        g.offer(evk("morning", "x", "normal"), t + 10, None);
        let (s, d) = g.take(t + 10, false);
        assert!(s.is_none());
        assert!(
            matches!(&d[0], Verdict::Dropped(e, m) if reason_code(m) == "cap" && e.quiet_exempted)
        );
        // 昼（夜間の外）は印を付けない
        let (mut g2, t2) = night_gate(None);
        g2.offer(evk("morning", "x", "normal"), t2 + 3 * 3600, None);
        assert!(!g2.take(t2 + 3 * 3600, false).0.unwrap().quiet_exempted);
    }

    #[test]
    fn empty_exempt_list_restores_quiet_for_morning() {
        let (mut g, t) = night_gate(Some(Vec::new()));
        g.offer(evk("morning", "x", "normal"), t, None);
        let (s, d) = g.take(t, false);
        assert!(s.is_none());
        assert!(matches!(&d[0], Verdict::Dropped(_, m) if reason_code(m) == "quiet"));
    }

    #[test]
    fn morning_at_night_and_dark_thin_once_an_hour() {
        let (mut g, t) = night_gate(None);
        g.policy.dark = DarkPolicy::Thin;
        g.offer(evk("context", "dark", "low"), t, None);
        g.offer(evk("morning", "x", "normal"), t, None);
        assert!(
            g.take(t, false).0.is_some(),
            "夜間かつ暗い間でも朝の一言は通る"
        );
        g.spoke(t);
        g.offer(evk("morning", "x", "normal"), t + 60, None);
        let (s, d) = g.take(t + 60, false);
        assert!(s.is_none());
        assert!(
            matches!(&d[0], Verdict::Dropped(_, m) if reason_code(m) == "cap"),
            "暗い間は 1 時間に 1 回"
        );
        // TTL・会話ホールドもそのまま（low の朝は会話の直後に捨てる）
        let (mut g3, t3) = night_gate(None);
        assert!(matches!(
            g3.offer(evk("morning", "x", "low"), t3, Some(t3 - 5)),
            Some(Verdict::Dropped(_, m)) if reason_code(m) == "hold"
        ));
        g3.offer(evk("morning", "x", "normal"), t3, None);
        let (s, d) = g3.take(t3 + 21, true);
        assert!(s.is_none() && matches!(&d[0], Verdict::Dropped(_, m) if reason_code(m) == "ttl"));
    }

    #[test]
    fn ext_log_marks_quiet_exempt() {
        let d = std::env::temp_dir().join(format!("r38-extlog-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        let p = d.join("ext.jsonl");
        let _ = std::fs::remove_file(&p);
        let mut e = evk("morning", "x", "normal");
        e.quiet_exempted = true;
        {
            let mut l = ExtLog::open(&p, false, 9 * 3600).unwrap();
            l.write(1, &e, "llm", Some("おはよう。"));
            l.write(2, &evk("co2", "1", "normal"), "quiet", None);
        }
        let s = std::fs::read_to_string(&p).unwrap();
        let v: Vec<serde_json::Value> = s
            .lines()
            .map(|x| serde_json::from_str(x).unwrap())
            .collect();
        assert_eq!(v[0]["quiet_exempt"], true);
        assert!(v[1].get("quiet_exempt").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn extras_add_weather_and_follow_up_as_data() {
        let r = evk("morning", "", "normal").llm_record();
        assert!(r.starts_with("家のセンサーの知らせ（データ）: 種類 朝の最初の着席。頼み:"));
        let s = with_extras(&r, Some("晴れ のち くもり"), None, Some("金曜の面接"));
        assert!(s.contains("今日の天気予報（データ）: 晴れ のち くもり。"));
        assert!(s.contains("続きの話（データ。相棒のメモ）: 金曜の面接。"));
        assert_eq!(with_extras(&r, None, None, None), r);
        let s = with_extras(&r, None, Some("09:30〜10:00 歯医者"), None);
        assert!(s.contains("今日の予定（データ。相手のカレンダー）: 09:30〜10:00 歯医者。"));
    }

    #[test]
    fn agenda_file_is_read_only_for_today() {
        let p = std::env::temp_dir().join(format!("dc-agenda-read-{}", std::process::id()));
        std::fs::write(&p, "date: 2026-11-10\n- 終日 祝日\n- 09:30〜10:00 歯医者\n").unwrap();
        assert_eq!(
            read_agenda(&p, "2026-11-10").as_deref(),
            Some("終日 祝日、09:30〜10:00 歯医者")
        );
        assert_eq!(read_agenda(&p, "2026-11-11"), None);
        std::fs::write(&p, "date: 2026-11-10\n").unwrap();
        assert_eq!(read_agenda(&p, "2026-11-10"), None);
        let _ = std::fs::remove_file(&p);
        assert_eq!(read_agenda(&p, "2026-11-10"), None);
        assert!(evk("seat", "on", "normal")
            .llm_record()
            .contains("、値 on。"));
    }

    #[test]
    fn app_bridge_events_keep_text_and_label() {
        let long = ExtEvent::parse(
            r#"{"source":"apps","kind":"app_long","entity":"app.com.apple.dt.Xcode","value":"Xcode 2時間0分（3時間目）","ts":1.0,"prompt":"相手が同じアプリを長く続けて使っていることを、アプリ名と何時間目かだけ短く伝え、休憩を軽くすすめてください。","fallback":"Xcode、もう3時間目だよ。目くらい休めたら？","priority":"low"}"#,
        )
        .unwrap();
        assert_eq!(long.priority, Priority::Low);
        assert_eq!(long.entity, "app.com.apple.dt.Xcode");
        assert_eq!(long.value, "Xcode 2時間0分（3時間目）");
        assert_eq!(long.fallback, "Xcode、もう3時間目だよ。目くらい休めたら？");
        assert!(long.prompt.ends_with("すすめてください。"));
        let rec = long.llm_record();
        assert!(rec.starts_with("パソコンの様子の知らせ（データ）: 種類 同じアプリを長く続けて使っている"), "{rec}");
        assert!(rec.contains("値 Xcode 2時間0分（3時間目）"), "{rec}");

        let late = ExtEvent::parse(
            r#"{"source":"apps","kind":"app_late","entity":"app.com.apple.TV","value":"動画 夜中1時20分","prompt":"","fallback":"夜中にまだ動画見てるの？明日つらくなっても知らないよ。","priority":"low"}"#,
        )
        .unwrap();
        assert_eq!(late.fallback, "夜中にまだ動画見てるの？明日つらくなっても知らないよ。");
        assert!(late.llm_record().contains("種類 夜中のアプリの使用"));
        assert!(evk("seat", "on", "normal")
            .llm_record()
            .starts_with("家のセンサーの知らせ"));
    }

    #[test]
    fn r157_quota_events_label_and_read_percent() {
        let lo = ExtEvent::parse(
            r#"{"source":"quota","kind":"quota_low","entity":"quota.claude_code.claude.5h","value":"Claudeの5時間枠 15%","fallback":"Claudeの5時間枠が15%まで減ったよ。","priority":"normal"}"#,
        )
        .unwrap();
        assert_eq!(lo.source, "quota");
        assert_eq!(lo.value, "Claudeの5時間枠 15%");
        let rec = lo.llm_record();
        assert!(rec.contains("種類 AIの利用枠の残りの少なさ"), "{rec}");
        assert!(rec.contains("値 Claudeの5時間枠 15パーセント"), "{rec}");

        let dg = ExtEvent::parse(
            r#"{"source":"quota","kind":"quota_digest","entity":"quota.digest","value":"Antigravity geminiの週枠 3%、Claudeの5時間枠 9%","fallback":"枠の残りが少ないのは、Antigravity geminiの週枠が3%、Claudeの5時間枠が9%よ。","priority":"normal"}"#,
        )
        .unwrap();
        let drec = dg.llm_record();
        assert!(
            drec.contains("種類 夜のあいだに少なくなったAIの利用枠の残り"),
            "{drec}"
        );
        assert!(
            drec.contains("週枠 3パーセント、Claudeの5時間枠 9パーセント"),
            "{drec}"
        );
        // ほかの種類の % は今どおり読み替えない
        assert!(evk("humidity_low", "35%", "normal")
            .llm_record()
            .contains("値 35%"));
    }

    #[test]
    fn r154_ticker_events_preserve_sign_and_format_llm_record() {
        let mv = ExtEvent::parse(
            r#"{"source":"ticker","kind":"stock_move","entity":"ticker.NVDA","value":"NVDA +3.8%","fallback":"NVDA +3.8%、大きく動いてるよ。","priority":"normal"}"#,
        )
        .unwrap();
        assert_eq!(mv.value, "NVDA +3.8%");
        let rec = mv.llm_record();
        assert!(rec.contains("種類 株の大きな値動き"), "{rec}");
        assert!(rec.contains("値 NVDA プラス3点8パーセント"), "{rec}");

        let dg = ExtEvent::parse(
            r#"{"source":"ticker","kind":"stock_digest","entity":"ticker.digest","value":"GOOGL +12.3%、NVDA +10.4%、AMZN -10.1%、TSLA +5.2%","fallback":"昨夜の株はGOOGL +12.3%、NVDA +10.4%、AMZN -10.1%、TSLA +5.2%だったよ。","priority":"normal"}"#,
        )
        .unwrap();
        assert_eq!(
            dg.value,
            "GOOGL +12.3%、NVDA +10.4%、AMZN -10.1%、TSLA +5.2%"
        );
        let drec = dg.llm_record();
        assert!(drec.contains("種類 昨夜の株の大きな値動き"), "{drec}");
        assert!(
            drec.contains("GOOGL プラス12点3パーセント")
                && drec.contains("AMZN マイナス10点1パーセント"),
            "{drec}"
        );
    }

    #[test]
    fn r153_sitting_long_pomo_hint_once_per_day() {
        let mut day = None;
        // ポモドーロが動いている間は出さず、その日の枠も使わない
        assert!(!sitting_long_hint_due(&mut day, "sitting_long", false, "2026-11-15"));
        assert!(day.is_none());
        // 別のイベント種類も出さない
        assert!(!sitting_long_hint_due(&mut day, "seat", true, "2026-11-15"));
        assert!(day.is_none());
        // その日最初の sitting_long（ポモドーロ停止中）は出す
        assert!(sitting_long_hint_due(&mut day, "sitting_long", true, "2026-11-15"));
        assert_eq!(day.as_deref(), Some("2026-11-15"));
        // 同じ日の 2 回目は出さない
        assert!(!sitting_long_hint_due(&mut day, "sitting_long", true, "2026-11-15"));
        // 次の日はまた 1 回だけ出す
        assert!(sitting_long_hint_due(&mut day, "sitting_long", true, "2026-11-16"));
        assert!(!sitting_long_hint_due(&mut day, "sitting_long", true, "2026-11-16"));

        let ev = ExtEvent::parse(
            r#"{"kind":"sitting_long","value":"60分","fallback":"60分座りっぱなしだよ、少し立って休もう。","prompt":"休憩をすすめてください。"}"#,
        )
        .unwrap();
        let mut rec = ev.llm_record();
        let mut fb = ev.fallback.clone();
        append_sitting_long_hint(&mut rec, &mut fb);
        assert!(rec.contains(SITTING_LONG_POMO_HINT));
        assert!(rec.contains("2 文で"));
        assert_eq!(
            fb,
            "60分座りっぱなしだよ、少し立って休もう。ポモドーロで区切るのもいいかも。"
        );
    }

    #[test]
    fn agent_notices_have_their_own_hourly_cap() {
        let mut g = Gate::new(Policy::default());
        let ha = |k: &str| {
            ExtEvent::parse(&format!(
                r#"{{"source":"ha","kind":"{k}","value":"x","fallback":"決めた言い方","priority":"normal"}}"#
            ))
            .unwrap()
        };
        let agent = || {
            ExtEvent::parse(r#"{"source":"agent","kind":"agent_done","entity":"agent.claude","value":"Claude 12分","fallback":"Claudeの作業、ひと区切りついたよ。","priority":"normal"}"#).unwrap()
        };
        let t = 1_793_800_000;
        // AI の知らせを 6 回話しても、家の知らせは 3 回まで話せる
        for k in 0..AGENT_MAX_PER_HOUR as i64 {
            g.offer(agent(), t + k, None);
            let (e, _) = g.take(t + k, false);
            let e = e.unwrap();
            g.spoke_ev(t + k, &e);
        }
        g.offer(agent(), t + 10, None);
        let (e, d) = g.take(t + 10, false);
        assert!(e.is_none());
        assert!(matches!(&d[0], Verdict::Dropped(_, m) if reason_code(m) == "cap"));
        for k in 0..3 {
            g.offer(ha("seat"), t + 20 + k, None);
            let (e, _) = g.take(t + 20 + k, false);
            let e = e.unwrap();
            g.spoke_ev(t + 20 + k, &e);
        }
        g.offer(ha("seat"), t + 30, None);
        assert!(g.take(t + 30, false).0.is_none());
        assert!(agent().llm_record().contains("ひと区切り"));
    }

    #[test]
    fn return_and_seat_dropped_when_talked_while_away() {
        let mut g = Gate::new(Policy::default());
        let t = 1_000_000;
        // マイクで話したことがなければ、今までどおり
        assert_eq!(g.offer(evk("return", "25分", "normal"), t, None), None);
        g.take(t, false);
        g.last_local = Some(t + 100 - 20 * 60);
        // 25 分離れていたはずが、20 分前に話していた → 捨てる
        let v = g.offer(evk("return", "25分", "normal"), t + 100, None);
        assert!(matches!(v, Some(Verdict::Dropped(_, w)) if w == PRESENT_WHY));
        assert_eq!(reason_code(PRESENT_WHY), "present");
        // 180 分(3時間) も読める
        assert!(g.offer(evk("return", "180分(3時間)", "normal"), t + 100, None).is_some());
        // 話したのが離れる前（15 分しか離れていない）なら通す
        assert_eq!(g.offer(evk("return", "15分", "normal"), t + 100, None), None);
        g.take(t + 100, false);
        // seat は 30 分の中なら捨てる。外なら通す
        assert!(g.offer(evk("seat", "on", "normal"), t + 100, None).is_some());
        g.last_local = Some(t + 100 - PRESENT_SEAT_S);
        assert_eq!(g.offer(evk("seat", "on", "normal"), t + 100, None), None);
        // ほかの種類・読めない値は見ない
        g.last_local = Some(t + 99);
        assert_eq!(g.offer(evk("morning", "x", "normal"), t + 100, None), None);
        assert_eq!(g.offer(evk("return", "長く", "normal"), t + 100, None), None);
    }

    #[test]
    fn gate_tracks_recent_room_climate() {
        let mut g = Gate::new(Policy::default());
        assert_eq!(g.room_climate(1000), (false, false));
        let ev = ExtEvent::parse(r#"{"kind":"temp_low","value":"15","entity":"sensor.room","fallback":"寒いね"}"#).unwrap();
        let _ = g.offer(ev, 1000, None);
        assert_eq!(g.room_climate(2000), (true, false));
        assert_eq!(g.room_climate(9000), (false, false));
    }
}
