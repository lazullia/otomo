//! オンデマンド部屋カメラ（`--room-cam SOCKET`、既定オフ）。
//!
//! - 普段はカメラを動かさない。視覚的な問いかけ（「部屋見て」「これ何？」「今どう見える？」など）のときだけ
//!   ローカル Unix ソケット経由で 1 枚だけ JPEG を受け取り、メモリ上で base64 化してローカル LLM（Gemma 4）へ渡す。
//! - 画像はディスクへ一切保存せず、送信後はバッファをゼロ埋めして破棄する（DC-ADR-3）。

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

pub const DEFAULT_SOCK: &str = "/tmp/desk-companion-cam.sock";
pub const SNAP_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_JPEG_BYTES: usize = 2 * 1024 * 1024;

/// 「〜してみて」系の非視覚表現（カメラを起動しない）。
const NON_VISUAL_MITE: &[&str] = &[
    "やってみて",
    "試してみて",
    "ためしてみて",
    "考えてみて",
    "かんがえてみて",
    "調べてみて",
    "しらべてみて",
    "聞いてみて",
    "きいてみて",
    "読んでみて",
    "よんでみて",
    "教えてみて",
    "言ってみて",
    "いってみて",
    "待ってみて",
    "食べてみて",
    "飲んでみて",
    "歌ってみて",
    "書いてみて",
    "作ってみて",
    "話してみて",
    "検索してみて",
    "確認してみて",
];

/// 直接的な視覚フレーズ（単体でカメラ撮影トリガーになる）。
const DIRECT_TRIGGERS: &[&str] = &[
    "部屋見て",
    "部屋みて",
    "部屋の様子",
    "部屋どう",
    "部屋どんな",
    "部屋きれい",
    "部屋散らか",
    "散らかってる",
    "片付いてる",
    "こっち見て",
    "こっちみて",
    "カメラ見て",
    "カメラみて",
    "カメラで見て",
    "カメラでみて",
    "カメラに映",
    "カメラに写",
    "後ろ見て",
    "後ろみて",
    "机見て",
    "机の上見て",
    "これ見て",
    "これみて",
    "これ何",
    "これなに",
    "あれ何",
    "あれなに",
    "何が見える",
    "なにが見える",
    "見えてる",
    "みえてる",
    "どう見える",
    "どうみえる",
    "映ってる",
    "写ってる",
    "うつってる",
    "見渡して",
    "カメラ越し",
];

/// 「見て／みて」と組み合わさると視覚的になる対象語。
const LOOK_TARGETS: &[&str] = &[
    "部屋",
    "机",
    "デスク",
    "外",
    "窓",
    "私",
    "わたし",
    "俺",
    "僕",
    "顔",
    "服",
    "手",
    "これ",
    "それ",
    "あれ",
    "こっち",
    "周り",
    "まわり",
    "カメラ",
    "画面",
    "今",
    "いま",
    "ちょっと",
];

/// 相手の発話が「カメラで部屋や物を見てほしい」依頼かどうかを判定する。
pub fn wants_vision(heard: &str) -> bool {
    let s = heard.trim();
    if s.is_empty() {
        return false;
    }
    if DIRECT_TRIGGERS.iter().any(|w| s.contains(w)) {
        return true;
    }
    let has_mite = s.contains("見て") || s.contains("みて");
    if !has_mite {
        return false;
    }
    let mut cleaned = s.to_string();
    for ng in NON_VISUAL_MITE {
        cleaned = cleaned.replace(ng, "");
    }
    if !(cleaned.contains("見て") || cleaned.contains("みて")) {
        return false;
    }
    LOOK_TARGETS.iter().any(|w| cleaned.contains(w))
}

/// 映像付きターンに添えるシステムメモ。
pub fn vision_system_hint() -> &'static str {
    "（いま部屋のカメラから1枚だけ見ている。実際に見えたものだけを自然なルナ口調で短く答えて。暗くて見えない・はっきりしないものは無理に推測せず、よく見えないと正直に言って）"
}

/// カメラ未接続・未許可時にハルシネーションを防ぐシステムメモ。
pub fn vision_unavailable_hint() -> &'static str {
    "（いまカメラに繋がっていないので部屋の様子は見えない。見えるふりはせず、今は見えないことを短く伝えて）"
}

/// 標準 Base64 エンコード（外部 crate なし）。
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    match input.len() - i {
        1 => {
            let n = (input[i] as u32) << 16;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// RoomCam.app の Unix ソケットへ 1 枚撮影を依頼し、JPEG の (base64, 元バイト数) を返す。
#[cfg(unix)]
pub fn snap_base64_with_len(sock: &Path, timeout: Duration) -> Result<(String, usize), String> {
    use std::os::unix::net::UnixStream;

    let mut s = UnixStream::connect(sock)
        .map_err(|e| format!("カメラへ繋げない（{}）", e.kind()))?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    s.write_all(b"snap\n")
        .map_err(|e| format!("撮影依頼を送れない（{}）", e.kind()))?;
    let mut hdr = [0u8; 4];
    s.read_exact(&mut hdr)
        .map_err(|e| format!("撮影結果を受け取れない（{}）", e.kind()))?;
    let len = u32::from_be_bytes(hdr) as usize;
    if len == 0 {
        return Err("カメラから映像を取れなかった".into());
    }
    if len > MAX_JPEG_BYTES {
        return Err(format!("映像が大きすぎる（{len} バイト）"));
    }
    let mut jpeg = vec![0u8; len];
    s.read_exact(&mut jpeg)
        .map_err(|e| format!("映像の途中で切れた（{}）", e.kind()))?;
    let b64 = base64_encode(&jpeg);
    jpeg.fill(0);
    Ok((b64, len))
}

#[cfg(not(unix))]
pub fn snap_base64_with_len(_sock: &Path, _timeout: Duration) -> Result<(String, usize), String> {
    Err("この OS では Unix ソケットカメラに未対応".into())
}

/// RoomCam.app の Unix ソケットへ 1 枚撮影を依頼し、JPEG をメモリ上で base64 化して返す。
pub fn snap_base64(sock: &Path, timeout: Duration) -> Result<String, String> {
    snap_base64_with_len(sock, timeout).map(|(b64, _)| b64)
}


/// ゆるい定期見守りの既定間隔（分）。
pub const WATCH_DEFAULT_MIN: u64 = 30;
/// 定期見守りで声かけしたあとの最小間隔（90 分）。
pub const WATCH_SAY_GAP_MS: u64 = 90 * 60_000;
/// 定期見守りの 1 日の声かけ上限。
pub const WATCH_MAX_PER_DAY: u32 = 4;
/// 起動直後に最初の見守りを行うまでの待ち（12 分）。
pub const WATCH_FIRST_DELAY_MS: u64 = 12 * 60_000;
/// 会話の直後は見守りを控える時間（3 分）。
pub const WATCH_AFTER_TALK_MS: u64 = 3 * 60_000;
/// 定期見守りの返答文字数上限。
pub const WATCH_MAX_CHARS: usize = 55;
/// 定期見守りの直前状況メモの文字数上限（メモリ内のみ）。
pub const WATCH_SCENE_MAX_CHARS: usize = 40;
/// 真っ暗・蓋閉め等で情報が極端に少ない JPEG を LLM 呼び出し前に弾く下限バイト数。
pub const MIN_WATCH_JPEG_BYTES: usize = 1500;

/// 撮影した JPEG が極端に小さく真っ暗・無効フレーム相当かを判定する。
pub fn watch_jpeg_too_dark(len: usize) -> bool {
    len < MIN_WATCH_JPEG_BYTES
}

const WATCH_SYSTEM_PROMPT: &str = "\
あなたは机の上にいる小さな相棒のルナです。少し偉そうで理屈っぽいですが根は面倒見がよく、相手のことを気にかけています。\
いま部屋のカメラをそっと1枚だけ見ました。\
次の2行だけで答えてください（余計な前置きや記号・絵文字は書かない）。\n\
1行目: 「状況: 」に続けて、いま見えた部屋の様子を客観的に15〜30文字で短く書く（暗くて見えないときは「状況: 暗くて見えない」）。\n\
2行目: 「一言: 」に続けて、普段や前回と変わらない・特に触れることがない・暗くてよく見えない場合は必ず「なし」とだけ書く。\
前回からの変化や軽く声をかけたくなる様子（人が戻って作業を始めた、飲み物や荷物が増えた、ずっと同じ姿勢で長時間作業している、部屋が明るくなった等）がある時だけ、\
日本語の親しい話し言葉で 1 文（40文字以内、です・ます無し）だけ短く声をかけてください。\
見えないものを推測で作り話にしたり、前回と同じ話題を繰り返したりしないでください。";

#[derive(Debug, Clone, Copy, Default)]
pub struct WatchCtx {
    pub now_ms: u64,
    pub local_day: i64,
    pub hour: u8,
    pub dark: bool,
    pub pomo_work: bool,
    pub muted: bool,
    pub sleeping: bool,
    pub busy: bool,
    pub quiet_for_ms: u64,
    pub winter: bool,
    pub cold: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchOutcome {
    Speak {
        line: String,
        scene: Option<String>,
    },
    Skip {
        reason: String,
        scene: Option<String>,
    },
}

fn clean_scene_memo(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = cleaned.trim().trim_matches(|c: char| matches!(c, '「' | '」' | '"' | '\''));
    if trimmed.chars().count() < 2
        || matches!(trimmed, "なし" | "無し" | "特になし" | "不明" | "SKIP")
    {
        return None;
    }
    let capped: String = trimmed.chars().take(WATCH_SCENE_MAX_CHARS).collect();
    Some(capped.trim().to_string())
}

/// 定期見守りの 2 行応答（「状況: ...」「一言: ...」）から (状況メモ, 声かけ文) を取り出す。
/// 1 行形式だけ返された場合も `parse_watch_reply` にフォールバックする。
pub fn parse_watch_response(raw: &str) -> (Option<String>, Option<String>) {
    let mut scene = None;
    let mut say_line = None;
    let mut loose_lines = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(rest) = ["状況:", "状況：", "様子:", "様子："]
            .iter()
            .find_map(|p| t.strip_prefix(p))
        {
            if scene.is_none() {
                scene = clean_scene_memo(rest);
            }
            continue;
        }
        if let Some(rest) = ["一言:", "一言：", "声かけ:", "声かけ：", "返事:", "返事："]
            .iter()
            .find_map(|p| t.strip_prefix(p))
        {
            say_line = Some(rest.trim().to_string());
            continue;
        }
        loose_lines.push(t);
    }
    let reply_src = match say_line {
        Some(s) => s,
        None if scene.is_some() => loose_lines.join(" "),
        None => raw.to_string(),
    };
    (scene, parse_watch_reply(&reply_src))
}

/// 定期見守りの LLM 応答を整形する。「なし」「特になし」「変化なし」「SKIP」等は None（沈黙）。
pub fn parse_watch_reply(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    let upper = t.to_ascii_uppercase();
    if upper == "SKIP" || upper.contains("SKIP") {
        return None;
    }
    let stripped = t.trim_matches(|c: char| matches!(c, '。' | '、' | '「' | '」' | '.' | '!' | '！' | ' ' | '\n'));
    if matches!(
        stripped,
        "" | "なし" | "無し" | "特になし" | "特に無し" | "変化なし" | "異常なし" | "なにもない" | "何もない"
    ) || stripped.starts_with("特になし")
        || stripped.starts_with("変化なし")
    {
        return None;
    }
    let (jp, _) = crate::llm::keep_japanese(t);
    let shaped = crate::llm::shape_reply(&jp, WATCH_MAX_CHARS)?;
    let (casual, _) = crate::llm::casual_tone(&shaped);
    let cleaned = casual.trim().to_string();
    if cleaned.chars().count() < 4 || cleaned == "なし" || cleaned == "なし。" {
        return None;
    }
    Some(cleaned)
}

/// ゆるい定期部屋見守り（非ブロッキングのバックグラウンド実行）。
pub struct RoomWatch {
    sock: std::path::PathBuf,
    llm_addr: String,
    llm_model: String,
    slot: Option<u32>,
    interval_ms: u64,
    next_at_ms: u64,
    last_spoke_ms: Option<u64>,
    day: Option<i64>,
    day_spoken: u32,
    last_comment: Option<String>,
    last_scene: Option<String>,
    day_notes: Vec<String>,
    paused: bool,
    rng: u64,
    rx: Option<std::sync::mpsc::Receiver<WatchOutcome>>,
}

impl RoomWatch {
    pub fn new(
        sock: std::path::PathBuf,
        llm_addr: String,
        llm_model: String,
        slot: Option<u32>,
        interval_min: u64,
        seed: u64,
    ) -> Self {
        let interval_ms = interval_min.clamp(5, 240) * 60_000;
        let first_delay = WATCH_FIRST_DELAY_MS.min(interval_ms);
        Self {
            sock,
            llm_addr,
            llm_model,
            slot,
            interval_ms,
            next_at_ms: first_delay,
            last_spoke_ms: None,
            day: None,
            day_spoken: 0,
            last_comment: None,
            last_scene: None,
            day_notes: Vec::new(),
            paused: false,
            rng: (seed ^ 0x524f_4f4d) | 1,
            rx: None,
        }
    }

    pub fn interval_min(&self) -> u64 {
        self.interval_ms / 60_000
    }

    pub fn is_running(&self) -> bool {
        self.rx.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// 定期見守りの一時停止を切り替える（切り替え後の paused 状態を返す）。
    pub fn toggle_paused(&mut self) -> bool {
        self.paused = !self.paused;
        self.paused
    }

    pub fn day_spoken(&self) -> u32 {
        self.day_spoken
    }

    pub fn last_scene(&self) -> Option<&str> {
        self.last_scene.as_deref()
    }

    /// iPad WebView 向けの短い状態表示。
    pub fn status_label(&self) -> String {
        if self.paused {
            "見守り停止中".to_string()
        } else if self.rx.is_some() {
            "部屋を確認中".to_string()
        } else {
            format!("見守り {}/{}", self.day_spoken, WATCH_MAX_PER_DAY)
        }
    }

    /// 夜のふりかえり向けに、今日の部屋見守りの様子を 1 行の短いメモへまとめる。
    pub fn daily_summary(&self) -> Option<String> {
        if self.day_notes.is_empty() {
            return None;
        }
        let picked: Vec<&str> = self
            .day_notes
            .iter()
            .rev()
            .take(2)
            .rev()
            .map(String::as_str)
            .collect();
        Some(format!("部屋の見守りでは「{}」と声をかけた", picked.join("」「")))
    }

    fn jitter_ms(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        // 0.90 〜 1.10 倍のゆらぎ
        let frac = ((x >> 40) as f64) / ((1u64 << 24) as f64);
        (self.interval_ms as f64 * (0.90 + 0.20 * frac)) as u64
    }

    fn sync_day(&mut self, local_day: i64) {
        if self.day != Some(local_day) {
            self.day = Some(local_day);
            self.day_spoken = 0;
            self.last_comment = None;
            self.last_scene = None;
            self.day_notes.clear();
        }
    }

    pub fn can_check(&self, ctx: WatchCtx) -> bool {
        if self.paused || self.rx.is_some() {
            return false;
        }
        if ctx.now_ms < self.next_at_ms {
            return false;
        }
        // 夜間無音帯（23:00〜07:00）・消灯・作業集中・ミュート・居眠り・会話中は撮らない
        if !(7..23).contains(&ctx.hour)
            || ctx.dark
            || ctx.pomo_work
            || ctx.muted
            || ctx.sleeping
            || ctx.busy
            || ctx.quiet_for_ms < WATCH_AFTER_TALK_MS
        {
            return false;
        }
        if self.day == Some(ctx.local_day) && self.day_spoken >= WATCH_MAX_PER_DAY {
            return false;
        }
        if self
            .last_spoke_ms
            .is_some_and(|t| ctx.now_ms.saturating_sub(t) < WATCH_SAY_GAP_MS)
        {
            return false;
        }
        true
    }

    /// 毎フレーム呼ぶ。必要なら裏スレッドで 1 枚チェックを始め、完了した声かけがあれば返す。
    pub fn tick(&mut self, ctx: WatchCtx) -> (Option<String>, Option<String>) {
        self.sync_day(ctx.local_day);
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(out) => {
                    self.rx = None;
                    let delay = self.jitter_ms();
                    self.next_at_ms = ctx.now_ms.saturating_add(delay);
                    match out {
                        WatchOutcome::Speak { line, scene } => {
                            if let Some(sc) = scene {
                                self.last_scene = Some(sc);
                            }
                            if self.paused
                                || ctx.busy
                                || ctx.pomo_work
                                || ctx.muted
                                || ctx.dark
                                || ctx.sleeping
                            {
                                return (
                                    None,
                                    Some("部屋見守り: 完了時に会話中・静かな状態だったため見送り".into()),
                                );
                            }
                            self.last_spoke_ms = Some(ctx.now_ms);
                            self.day_spoken = self.day_spoken.saturating_add(1);
                            self.last_comment = Some(line.clone());
                            if self.day_notes.len() < WATCH_MAX_PER_DAY as usize {
                                self.day_notes.push(line.clone());
                            }
                            return (
                                Some(line),
                                Some(format!(
                                    "部屋見守り: 一言かける（本日 {}/{} 回目）",
                                    self.day_spoken, WATCH_MAX_PER_DAY
                                )),
                            );
                        }
                        WatchOutcome::Skip { reason, scene } => {
                            if let Some(sc) = scene {
                                self.last_scene = Some(sc);
                            }
                            return (None, Some(format!("部屋見守り: {reason}")));
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return (None, None),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.rx = None;
                    let delay = self.jitter_ms();
                    self.next_at_ms = ctx.now_ms.saturating_add(delay);
                    return (None, Some("部屋見守り: 処理が途中で終わった".into()));
                }
            }
        }
        if !self.can_check(ctx) {
            return (None, None);
        }
        let sock = self.sock.clone();
        let addr = self.llm_addr.clone();
        let model = self.llm_model.clone();
        let slot = self.slot;
        let prev_comment = self.last_comment.clone();
        let prev_scene = self.last_scene.clone();
        let chilly = ctx.winter || ctx.cold;
        let (tx, rx) = std::sync::mpsc::channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let outcome = run_watch_once(
                &sock,
                &addr,
                &model,
                slot,
                prev_scene.as_deref(),
                prev_comment.as_deref(),
                chilly,
            );
            let _ = tx.send(outcome);
        });
        (None, Some("部屋見守り: そっと 1 枚確認中".into()))
    }
}

fn build_watch_user_text(
    prev_scene: Option<&str>,
    prev_comment: Option<&str>,
    chilly: bool,
) -> String {
    let mut parts = vec!["今の部屋の様子です。".to_string()];
    if let Some(s) = prev_scene {
        parts.push(format!("前回の様子: {s}。"));
    }
    if let Some(p) = prev_comment {
        parts.push(format!("前回かけた一言: {p}。"));
    }
    if chilly {
        parts.push("寒い季節・冷えやすい日なので、温かい飲み物や防寒を気遣う一言も自然なら構いません。".to_string());
    }
    parts.push("特に新しい変化や触れることがなければ「一言: なし」にしてください。".to_string());
    parts.join("")
}

fn run_watch_once(
    sock: &Path,
    llm_addr: &str,
    llm_model: &str,
    slot: Option<u32>,
    prev_scene: Option<&str>,
    prev_comment: Option<&str>,
    chilly: bool,
) -> WatchOutcome {
    let (mut b64, jpeg_len) = match snap_base64_with_len(sock, SNAP_TIMEOUT) {
        Ok(v) => v,
        Err(e) => {
            return WatchOutcome::Skip {
                reason: format!("撮影見送り（{e}）"),
                scene: None,
            }
        }
    };
    if watch_jpeg_too_dark(jpeg_len) {
        // 真っ暗・無効フレームは LLM を呼ばずに即破棄する（DC-ADR-3）
        unsafe {
            b64.as_bytes_mut().fill(0);
        }
        drop(b64);
        return WatchOutcome::Skip {
            reason: format!("暗すぎるため見送り（{jpeg_len} バイト）"),
            scene: None,
        };
    }
    let user_text = build_watch_user_text(prev_scene, prev_comment, chilly);
    let mut body = serde_json::json!({
        "model": llm_model,
        "max_tokens": 112,
        "temperature": 0.3,
        "stream": false,
        "messages": [
            {"role": "system", "content": WATCH_SYSTEM_PROMPT},
            {
                "role": "user",
                "content": [
                    {"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{b64}")}},
                    {"type": "text", "text": user_text},
                ]
            }
        ]
    });
    if let Some(n) = slot {
        body["id_slot"] = serde_json::json!(n);
        body["cache_prompt"] = serde_json::json!(false);
    }
    let mut req = body.to_string();
    drop(body);
    // 画像 base64 をメモリ上からすぐ消す（DC-ADR-3）
    unsafe {
        b64.as_bytes_mut().fill(0);
    }
    drop(b64);

    let res = crate::llm::http_post(llm_addr, "/v1/chat/completions", &req, Duration::from_secs(20));
    // リクエスト JSON に含まれる base64 文字列も送信後すぐにゼロ埋め破棄する（DC-ADR-3）
    unsafe {
        req.as_bytes_mut().fill(0);
    }
    drop(req);

    match res {
        Ok((200, text)) => {
            let content = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v["choices"][0]["message"]["content"].as_str().map(str::to_string))
                .unwrap_or_default();
            let (scene, line) = parse_watch_response(&content);
            match line {
                Some(line) => WatchOutcome::Speak { line, scene },
                None => WatchOutcome::Skip {
                    reason: "特に変化なし（見送り）".into(),
                    scene,
                },
            }
        }
        Ok((code, _)) => WatchOutcome::Skip {
            reason: format!("LLM HTTP {code} のため見送り"),
            scene: None,
        },
        Err(e) => WatchOutcome::Skip {
            reason: format!("LLM 確認失敗（{e}）"),
            scene: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wants_vision_distinguishes_visual_and_non_visual() {
        for q in [
            "ルナ、部屋見て",
            "これ何？",
            "今どう見える？",
            "ちょっと机の上見てよ",
            "カメラに映ってる？",
            "部屋散らかってるかな",
            "こっち見て",
        ] {
            assert!(wants_vision(q), "should trigger vision: {q}");
        }
        for q in [
            "明日の天気調べてみて",
            "ちょっと考えてみて",
            "それやってみて",
            "音楽かけて",
            "おはよう",
            "こむぎ元気？",
            "Claudeに聞いてみて",
        ] {
            assert!(!wants_vision(q), "should NOT trigger vision: {q}");
        }
    }

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[cfg(unix)]
    #[test]
    fn snap_base64_reads_length_prefixed_jpeg_over_unix_socket() {
        use std::os::unix::net::UnixListener;
        let p = std::env::temp_dir().join(format!("dc-vision-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let listener = UnixListener::bind(&p).unwrap();
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut buf = [0u8; 16];
            let n = conn.read(&mut buf).unwrap();
            assert_eq!(&buf[..n], b"snap\n");
            let fake_jpeg = b"\xff\xd8\xff\xe0TEST";
            conn.write_all(&(fake_jpeg.len() as u32).to_be_bytes()).unwrap();
            conn.write_all(fake_jpeg).unwrap();
        });
        let b64 = snap_base64(&p, Duration::from_secs(2)).unwrap();
        handle.join().unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!(b64, base64_encode(b"\xff\xd8\xff\xe0TEST"));
    }

    #[test]
    fn parse_watch_reply_filters_skip_and_shapes_comments() {
        assert_eq!(parse_watch_reply("なし"), None);
        assert_eq!(parse_watch_reply("なし。"), None);
        assert_eq!(parse_watch_reply("特になし。"), None);
        assert_eq!(parse_watch_reply("SKIP"), None);
        assert_eq!(parse_watch_reply("  "), None);
        let ok = parse_watch_reply("あら、飲み物増えたのね。水分補給は大事よ。").unwrap();
        assert!(ok.contains("飲み物"), "{ok}");
    }

    #[test]
    fn room_watch_respects_quiet_dark_pomo_and_daily_cap() {
        let mut w = RoomWatch::new(
            std::path::PathBuf::from("/tmp/none.sock"),
            "127.0.0.1:8081".into(),
            "gemma4".into(),
            Some(1),
            30,
            7,
        );
        let base = WatchCtx {
            now_ms: WATCH_FIRST_DELAY_MS + 1000,
            local_day: 100,
            hour: 14,
            dark: false,
            pomo_work: false,
            muted: false,
            sleeping: false,
            busy: false,
            quiet_for_ms: WATCH_AFTER_TALK_MS + 1000,
            ..WatchCtx::default()
        };
        assert!(w.can_check(base));
        assert!(!w.can_check(WatchCtx { hour: 23, ..base }));
        assert!(!w.can_check(WatchCtx { hour: 6, ..base }));
        assert!(!w.can_check(WatchCtx { dark: true, ..base }));
        assert!(!w.can_check(WatchCtx { pomo_work: true, ..base }));
        assert!(!w.can_check(WatchCtx { muted: true, ..base }));
        assert!(!w.can_check(WatchCtx { sleeping: true, ..base }));
        assert!(!w.can_check(WatchCtx { busy: true, ..base }));
        assert!(!w.can_check(WatchCtx { quiet_for_ms: 10_000, ..base }));
        w.day = Some(100);
        w.day_spoken = WATCH_MAX_PER_DAY;
        assert!(!w.can_check(base));
        w.sync_day(101);
        assert!(w.can_check(WatchCtx { local_day: 101, ..base }));
        assert!(w.toggle_paused());
        assert!(!w.can_check(WatchCtx { local_day: 101, ..base }));
        assert_eq!(w.status_label(), "見守り停止中");
        assert!(!w.toggle_paused());
        assert_eq!(w.status_label(), "見守り 0/4");
    }

    #[test]
    fn parse_watch_response_extracts_scene_and_comment() {
        let (sc, say) = parse_watch_response(
            "状況: 机に人が戻ってPC作業中、マグカップあり\n一言: おかえり、温かい飲み物用意したんだね。",
        );
        assert_eq!(sc.as_deref(), Some("机に人が戻ってPC作業中、マグカップあり"));
        assert!(say.as_deref().is_some_and(|s| s.contains("温かい飲み物")));

        let (sc2, say2) = parse_watch_response("状況：静かな部屋、人は不在\n一言：なし");
        assert_eq!(sc2.as_deref(), Some("静かな部屋、人は不在"));
        assert_eq!(say2, None);

        // 1行だけ返ってきた場合もフォールバックで動く
        let (sc3, say3) = parse_watch_response("あら、飲み物増えたのね。水分補給は大事よ。");
        assert_eq!(sc3, None);
        assert!(say3.as_deref().is_some_and(|s| s.contains("飲み物")));
    }

    #[test]
    fn watch_jpeg_dark_guard_and_user_text_and_daily_summary() {
        assert!(watch_jpeg_too_dark(0));
        assert!(watch_jpeg_too_dark(MIN_WATCH_JPEG_BYTES - 1));
        assert!(!watch_jpeg_too_dark(MIN_WATCH_JPEG_BYTES));

        let prompt = build_watch_user_text(Some("不在だった"), Some("おかえり"), true);
        assert!(prompt.contains("前回の様子: 不在だった"));
        assert!(prompt.contains("前回かけた一言: おかえり"));
        assert!(prompt.contains("温かい飲み物"));

        let mut w = RoomWatch::new(
            std::path::PathBuf::from("/tmp/none.sock"),
            "127.0.0.1:8081".into(),
            "gemma4".into(),
            Some(1),
            30,
            11,
        );
        assert_eq!(w.daily_summary(), None);
        w.day = Some(100);
        w.day_notes.push("温かい飲み物いいね".into());
        assert!(w
            .daily_summary()
            .as_deref()
            .is_some_and(|s| s.contains("温かい飲み物いいね")));
        w.sync_day(101);
        assert_eq!(w.daily_summary(), None);
        assert_eq!(w.last_scene(), None);
    }
}
