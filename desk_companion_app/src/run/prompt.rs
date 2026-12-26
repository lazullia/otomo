//! 返事の頼みに添えるもの（前のやり取り・記憶・予定やメールの問い）と、忘れての頼み

use super::*;

/// r84: 返事の頼みの頭に入れるもの（今日の日付・場所の 1 行と、記憶の塊）。記録には字数と理由だけ
#[allow(clippy::too_many_arguments)]
pub(super) fn ask_block(
    ctx: Option<&crate::context::Context>,
    wx: Option<&crate::weather::Weather>,
    mc: Option<&crate::mailcal::MailCal>,
    mem: Option<&mut crate::memory::Memory>,
    llm: Option<&ReplyWorker>,
    heard: &str,
    now: u64,
    log: &mut Logger,
) -> Option<String> {
    llm?;
    let now_s = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let c = ctx.and_then(|c| c.block_for(heard, now_s));
    if let Some(c) = c.as_ref() {
        log.line(format!(
            "今日の日付{}を添えた（{} 字）",
            if ctx.is_some_and(|x| x.place.is_some()) {
                "・場所"
            } else {
                ""
            },
            c.chars().count()
        ));
    }
    let w = wx.and_then(|w| w.block_for(heard, now));
    if let Some(w) = w.as_ref() {
        log.line(format!("天気予報を添えた（{} 字）", w.chars().count()));
    }
    // r110: 予定・メールを聞かれたときだけ、今日の予定と今日届いたメールの知らせの数
    let pm = mc.and_then(|m| m.block_for(heard, now_s));
    if let Some(pm) = pm.as_ref() {
        log.line(format!(
            "今日の予定・メールの知らせを添えた（{} 字、r110）",
            pm.chars().count()
        ));
    }
    let m = memory_block(mem, llm, heard, log);
    match (c, w, pm, m) {
        (None, None, None, None) => None,
        (c, w, pm, m) => Some(format!(
            "{}{}{}{}",
            c.unwrap_or_default(),
            w.unwrap_or_default(),
            pm.unwrap_or_default(),
            m.unwrap_or_default()
        )),
    }
}

/// r48: 返事の頼みに入れる記憶の塊（入れる条件のときだけ）。記録には字数・見込み・理由だけを出す
pub(super) fn memory_block(
    mem: Option<&mut crate::memory::Memory>,
    llm: Option<&ReplyWorker>,
    heard: &str,
    log: &mut Logger,
) -> Option<String> {
    llm?;
    let (b, why) = mem?.block_for(heard)?;
    let n = crate::memory::inner_chars(&b);
    log.line(format!(
        "記憶: 入れた（{n} 字、見込み 約 {}〜{n} トークン、{why}）",
        n * 2 / 3
    ));
    Some(b)
}

/// r100: 前のやり取りから、これだけ話さなければ別の会話とみなして空にする（ms）
pub const SESSION_GAP_MS: u64 = 600_000;

/// r100: 前のやり取り（送ったとおりの相手の文, 返事, 時刻）。会話の間は後ろに足すだけにして、llama-server が
/// 前の頼みの KV をそのまま使えるようにする（前から 1 組ずつ落とすと、その後ろを毎回計算し直すことになる）
#[derive(Default)]
pub struct ConvHistory {
    pub(super) pairs: std::collections::VecDeque<(String, String, u64)>,
    /// 最後に返事を頼んだ（聞いた文, 送った相手の文）。先回りで頼んだものも
    pub(super) sent: Option<(String, String)>,
    /// 声の「それメモしといて」向けに、内部ブロックを除いた直近の (聞いた文, 返事, 時刻) を 1 組だけ持つ
    pub(super) last_raw: Option<(String, String, u64)>,
}

impl ConvHistory {
    /// 頼んだときに、送った相手の文を覚える（記憶・日付の塊を含めて、送ったとおりに）
    pub fn sent(&mut self, heard: &str, block: Option<&str>) {
        self.sent = Some((
            heard.to_string(),
            format!("{}{}", block.unwrap_or(""), crate::llm::user_message(heard)),
        ));
    }

    /// 返事をしたやり取りを足す。`max` 組を超えたら、古い方の半分を落とす（計算し直しは、その 1 回だけ）
    pub fn push(&mut self, heard: &str, reply: &str, now: u64, max: usize) {
        if self
            .pairs
            .back()
            .is_some_and(|(_, _, at)| now.saturating_sub(*at) > SESSION_GAP_MS)
        {
            self.pairs.clear();
        }
        let user = match self.sent.take() {
            Some((h, u)) if h == heard => u,
            _ => crate::llm::user_message(heard),
        };
        if !heard.starts_with("（相手は話していない。") && !heard.trim().is_empty() {
            self.last_raw = Some((heard.to_string(), reply.to_string(), now));
        }
        self.pairs.push_back((user, reply.to_string(), now));
        if self.pairs.len() > max.max(1) {
            let keep = max.max(1) / 2;
            while self.pairs.len() > keep {
                self.pairs.pop_front();
            }
        }
    }

    /// 直近のやり取り（記憶ブロックを含まない生の文。`SESSION_GAP_MS` 内のみ）。
    pub fn last_raw_pair(&self, now: u64) -> Option<(&str, &str)> {
        self.last_raw
            .as_ref()
            .filter(|(_, _, at)| now.saturating_sub(*at) <= SESSION_GAP_MS)
            .map(|(h, r, _)| (h.as_str(), r.as_str()))
    }

    /// r110: ルナから話した知らせ（メール・予定・朝の一言・ラジオ）を、前のやり取りに短く足す。
    /// 相手の文の側には「相手は話していない。いま知らせを話した」という決めた文を入れる（続けて聞かれたときに答えられるように）。
    /// 記憶（`memory`）には足さない（種類と件数だけの決まりはそのまま）
    pub fn push_notice(&mut self, label: &str, said: &str, now: u64, max: usize) {
        let said = said.trim();
        if said.is_empty() {
            return;
        }
        let user = notice_user_text(label);
        // 「相手: 」を付けずに、決めた文のまま入れる（相手が話したことにしない）
        let keep_sent = self.sent.replace((user.clone(), user.clone()));
        self.push(&user, said, now, max);
        self.sent = keep_sent;
    }

    /// r101: 「今のは忘れて」で消したやり取りを、前のやり取りからも落とす（最後の 1 組）
    pub fn forget_last(&mut self) {
        self.pairs.pop_back();
        self.sent = None;
        self.last_raw = None;
    }

    pub fn forget_pair(&mut self, heard: &str, reply: &str) {
        if let Some(i) = self
            .pairs
            .iter()
            .rposition(|(u, r, _)| r == reply && u.contains(heard))
        {
            self.pairs.remove(i);
            self.sent = None;
        }
    }

    /// 今の会話のやり取り（古い順）。最後のやり取りから `SESSION_GAP_MS` を過ぎていたら空
    pub fn current(&self, now: u64) -> Vec<(String, String)> {
        match self.pairs.back() {
            Some((_, _, at)) if now.saturating_sub(*at) <= SESSION_GAP_MS => self
                .pairs
                .iter()
                .map(|(a, b, _)| (a.clone(), b.clone()))
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// r110: 前のやり取りに足す知らせの相手の側の文
pub fn notice_user_text(label: &str) -> String {
    format!(
        "（相手は話していない。いま、あなたから相手に{label}を話した。続けて聞かれたら、この知らせで話したことだけを使い、知らないことは知らないと言う）"
    )
}

/// r110: 前のやり取りに足す外のイベントの知らせの名前（足さないものは None）
pub fn notice_label(source: &str, kind: &str) -> Option<&'static str> {
    match (source, kind) {
        ("mail", "mail_new") => Some("メールの新着の知らせ"),
        ("mail", "mail_suspicious") => Some("怪しいメールの知らせ"),
        ("mail", _) => Some("メールの知らせ"),
        ("cal", _) => Some("予定の知らせ"),
        // r154: 株の値動きの知らせ（ticker-bridge）
        ("ticker", "stock_move") => Some("株の値動きの知らせ"),
        ("ticker", "stock_digest") => Some("昨夜の株の知らせ"),
        ("ticker", _) => Some("株の知らせ"),
        // r157: AI の利用枠の残りの知らせ（ticker-bridge の quota）
        ("quota", "quota_digest") => Some("夜のあいだの利用枠の知らせ"),
        ("quota", _) => Some("AIの利用枠の知らせ"),
        // AI の作業の様子（agent-notify）
        ("agent", "agent_wait") => Some("AIの確認待ちの知らせ"),
        ("agent", _) => Some("AIの作業の知らせ"),
        ("apps", _) => Some("使っているアプリの知らせ"),
        (_, "morning") => Some("朝のあいさつ"),
        _ => None,
    }
}

/// r100: 今の会話のやり取りを返事の作り手に渡す。`on` でなければ何もしない。渡した組の数
pub(super) fn send_history(
    llm: Option<&ReplyWorker>,
    hist: &ConvHistory,
    on: bool,
    now: u64,
) -> usize {
    if !on {
        return 0;
    }
    let h = hist.current(now);
    let k = h.len();
    if let Some(l) = llm {
        l.set_history(h);
    }
    k
}

/// r59: 声の「今のは忘れて」。話す決めた文と、聞き返した（答えを待つ）かを返す。当たらなければ None（普段どおり答える）。
/// 記録には件数と結果だけを出す（頼み・答え・消した中身は出さない）
pub(super) fn forget_step(
    mem: Option<&mut crate::memory::Memory>,
    ask: &mut Option<u64>,
    heard: &str,
    now: u64,
    log: &mut Logger,
) -> Option<(&'static str, bool)> {
    use crate::memory::voice;
    let m = mem.filter(|m| m.voice_forget())?;
    if let Some(until) = ask.take() {
        if now <= until {
            match voice::answer(heard) {
                voice::Answer::Yes => {
                    let mut notes = Vec::new();
                    let n = m.forget_last(&mut notes);
                    notes.into_iter().for_each(|x| log.line(x));
                    log.line(format!(
                        "忘れて: 答えは「消してよい」。今日の会話の最後の {n} 件を消した"
                    ));
                    return Some((if n > 0 { voice::FORGOT } else { voice::NOTHING }, false));
                }
                voice::Answer::No => {
                    log.line("忘れて: 答えは「消さない」。消さなかった".into());
                    return Some((voice::KEPT, false));
                }
                voice::Answer::Other => {
                    log.line("忘れて: 答えが分からないので消さずに、普段どおり答える".into());
                }
            }
        } else {
            log.line("忘れて: 答えを待つ時間が過ぎたので消さなかった".into());
        }
    }
    if !voice::is_request(heard) {
        return None;
    }
    let n = m.today_turns();
    if n == 0 {
        log.line("忘れて: 頼まれたが今日の会話の記録が無い".into());
        return Some((voice::NOTHING, false));
    }
    *ask = Some(now + voice::CONFIRM_MS);
    log.line(format!(
        "忘れて: 頼まれたので聞き返す（今日の会話の記録 {n} 件。{} 秒以内の答えを待つ）",
        voice::CONFIRM_MS / 1000
    ));
    Some((voice::ASK, true))
}

pub(super) fn diary_step(
    mem: Option<&crate::memory::Memory>,
    heard: &str,
    log: &mut Logger,
) -> Option<String> {
    let (text, note) = mem?.diary_say(heard)?;
    log.line(note);
    Some(text)
}

/// 調べもの結果のメモ保存対象として有効な経過時間（15 分）。
pub const SAVE_DELEGATE_TTL_MS: u64 = 15 * 60_000;

/// 声の「それメモしといて」（`--memory-notes` があるときだけ）。
/// 直近の調べもの結果（出典つき）があれば優先して保存し、無ければ直前の会話のやり取りを保存する。
pub(super) fn save_note_step(
    mem: Option<&mut crate::memory::Memory>,
    last_dg: Option<&(String, String, u64)>,
    conv_hist: &ConvHistory,
    heard: &str,
    now: u64,
    log: &mut Logger,
) -> Option<String> {
    if !crate::memory::notes::is_save_request(heard) {
        return None;
    }
    let m = mem.filter(|m| m.has_notes())?;
    let subject = crate::memory::notes::extract_save_subject(heard);
    let fresh_dg = last_dg.filter(|(_, res, at)| {
        !res.trim().is_empty() && now.saturating_sub(*at) <= SAVE_DELEGATE_TTL_MS
    });
    let (who, title_hint, req, ans) = if let Some((q, res, _)) = fresh_dg {
        (
            "調べもの",
            subject.as_deref().unwrap_or(q.as_str()).to_string(),
            q.clone(),
            res.clone(),
        )
    } else if let Some((h, r)) = conv_hist.last_raw_pair(now) {
        (
            "会話メモ",
            subject.as_deref().unwrap_or(h).to_string(),
            h.to_string(),
            r.to_string(),
        )
    } else if let Some(sub) = subject {
        ("会話メモ", sub.clone(), sub, heard.trim().to_string())
    } else {
        return Some("まだ直前の話がないみたい。何をメモするか一緒に言ってね。".to_string());
    };
    let mut notes = Vec::new();
    let res = m.save_voice_note(&title_hint, who, &req, &ans, &mut notes)?;
    notes.into_iter().for_each(|n| log.line(n));
    match res {
        Ok(title) => Some(format!("「{title}」でメモに残しておいたよ。")),
        Err(_) => Some("ごめん、今はメモを書き込めなかったみたい。".to_string()),
    }
}

/// r158: Claude / Gemini への作業の頼み（`--task-ask` のときだけ）。聞き返し・答え・札を書くのはこの中。
/// この機能が答えるなら（返事の文, 答えを呼びかけなしで聞くか）を返す。記録には頼みの文を書かない
pub(super) fn task_ask_step(
    ta: Option<&mut crate::task_ask::TaskAsk>,
    heard: &str,
    now: u64,
    log: &mut Logger,
) -> Option<(String, bool)> {
    let ta = ta?;
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut notes = Vec::new();
    let r = ta.step(heard, now, now_unix, &mut notes);
    notes.into_iter().for_each(|n| log.line(n));
    r.map(|r| (r.text, r.wants_answer))
}

#[cfg(test)]
mod notice_history_tests {
    use super::*;

    #[test]
    fn forget_pair_drops_only_the_matching_turn() {
        let mut h = ConvHistory::default();
        h.push("ケーキを買ったよ", "いいね", 0, 10);
        h.push("明日は雨かな", "傘を持っていけ", 1, 10);
        h.push("おやすみ", "おやすみ", 2, 10);
        h.forget_pair("明日は雨かな", "べつの返事");
        assert_eq!(h.current(2).len(), 3);
        h.forget_pair("明日は雨かな", "傘を持っていけ");
        let left: Vec<String> = h.current(2).into_iter().map(|p| p.1).collect();
        assert_eq!(left, ["いいね", "おやすみ"]);
    }

    #[test]
    fn r158_task_ask_off_never_intercepts_and_on_asks_first() {
        let mut log = Logger::new(None, std::time::Instant::now());
        // オフ（--task-ask なし）: 頼みの文でも横取りしない（普段どおり LLM へ）
        assert_eq!(
            task_ask_step(None, "Claudeに天気のこと頼んで", 0, &mut log),
            None
        );
        // 止める頼みも、オフなら横取りしない
        for t in ["さっきの依頼やめて", "Claudeの依頼キャンセル"] {
            assert_eq!(task_ask_step(None, t, 0, &mut log), None, "{t}");
        }
        // オン: まず聞き返す（答えを呼びかけなしで聞く）。話題の文は横取りしない
        let d = std::env::temp_dir().join(format!("dc-r158-run-{}", std::process::id()));
        let mut ta = crate::task_ask::TaskAsk::new(d.clone(), 60);
        assert_eq!(
            task_ask_step(Some(&mut ta), "Claude便利だよね", 0, &mut log),
            None
        );
        let (text, asked) =
            task_ask_step(Some(&mut ta), "Claudeに天気のこと頼んで", 0, &mut log).unwrap();
        assert!(asked && text.ends_with("いい？"));
        assert!(!d.exists(), "聞き返しの前は札も置き場も作らない");
        // r171: 中身の無い「Geminiに頼みたい」も LLM には渡さず、何を頼むかを聞く
        let mut tb = crate::task_ask::TaskAsk::new(
            std::env::temp_dir().join(format!("dc-r171-run-{}", std::process::id())),
            60,
        );
        let (text, asked) =
            task_ask_step(Some(&mut tb), "Geminiに頼みたい", 0, &mut log).unwrap();
        assert!(asked && text.contains("何を"));
    }

    #[test]
    fn notice_goes_into_history_and_follow_up_keeps_sent() {
        let mut h = ConvHistory::default();
        h.push_notice(
            "メールの新着の知らせ",
            "田中さんからメールが来たよ。",
            1_000,
            40,
        );
        let cur = h.current(2_000);
        assert_eq!(cur.len(), 1);
        assert_eq!(cur[0].0, notice_user_text("メールの新着の知らせ"));
        assert_eq!(cur[0].1, "田中さんからメールが来たよ。");
        // 続けて聞かれた（頼んだ文が sent に残っていても、知らせを足したことで消えない）
        h.sent("誰から？", Some("（日付）\n"));
        h.push_notice("ラジオの一言", "きょうの朝のひとこと。", 1_500, 40);
        h.push("誰から？", "田中さんからだよ。", 3_000, 40);
        let cur = h.current(3_000);
        assert_eq!(cur.len(), 3);
        assert!(cur[2].0.starts_with("（日付）\n"), "{:?}", cur[2]);
    }

    #[test]
    fn empty_notice_is_skipped_and_old_session_cleared() {
        let mut h = ConvHistory::default();
        h.push_notice("予定の知らせ", "  ", 0, 40);
        assert!(h.current(0).is_empty());
        h.push("やあ", "やあ", 0, 40);
        h.push_notice("予定の知らせ", "10分後に会議だよ。", SESSION_GAP_MS + 1, 40);
        assert_eq!(h.current(SESSION_GAP_MS + 1).len(), 1, "前の会話は空にする");
    }

    #[test]
    fn labels() {
        assert_eq!(
            notice_label("mail", "mail_new"),
            Some("メールの新着の知らせ")
        );
        assert_eq!(notice_label("cal", "pre_event"), Some("予定の知らせ"));
        assert_eq!(
            notice_label("ticker", "stock_move"),
            Some("株の値動きの知らせ")
        );
        assert_eq!(
            notice_label("ticker", "stock_digest"),
            Some("昨夜の株の知らせ")
        );
        assert_eq!(
            notice_label("quota", "quota_low"),
            Some("AIの利用枠の知らせ")
        );
        assert_eq!(
            notice_label("quota", "quota_digest"),
            Some("夜のあいだの利用枠の知らせ")
        );
        assert_eq!(
            notice_label("apps", "app_long"),
            Some("使っているアプリの知らせ")
        );
        assert_eq!(notice_label("ha", "morning"), Some("朝のあいさつ"));
        assert_eq!(notice_label("ha", "seat"), None);
        assert_eq!(notice_label("ha", "dark"), None);
    }

    #[test]
    fn save_note_step_saves_delegate_or_last_turn_when_notes_enabled() {
        let dir = std::env::temp_dir().join(format!("dc-save-note-step-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mem_dir = dir.join("mem");
        let notes_dir = dir.join("notes");
        let mut init_notes = Vec::new();
        let mut mem = crate::memory::Memory::open(
            &mem_dir,
            None,
            9 * 3600,
            Some("2026-12-02".into()),
            false,
            &mut init_notes,
        )
        .unwrap();
        let mut log = Logger::new(None, std::time::Instant::now());
        let mut h = ConvHistory::default();
        h.push("販路の相談", "直売所から試してみよう。", 1_000, 10);

        // --memory-notes 未設定なら横取りしない
        assert_eq!(
            save_note_step(Some(&mut mem), None, &h, "それメモしといて", 2_000, &mut log),
            None
        );

        mem.set_notes(&notes_dir, &mut init_notes);
        // 調べもの結果があれば優先して保存
        let dg = (
            "就農準備資金".to_string(),
            "年間150万円。\n出典: maff.go.jp".to_string(),
            1_500u64,
        );
        let r1 = save_note_step(
            Some(&mut mem),
            Some(&dg),
            &h,
            "それメモしといて",
            2_000,
            &mut log,
        )
        .unwrap();
        assert!(r1.contains("就農準備資金"), "{r1}");

        // 調べものが期限切れなら直前の会話を保存
        let r2 = save_note_step(
            Some(&mut mem),
            Some(&dg),
            &h,
            "今の話メモしておいて",
            2_000 + SAVE_DELEGATE_TTL_MS + 1,
            &mut log,
        )
        .unwrap();
        // 直前会話の時刻も SESSION_GAP_MS を過ぎているので話がない扱いになる
        assert!(r2.contains("直前の話がない"), "{r2}");

        h.push("販路の相談", "直売所から試してみよう。", 10_000, 10);
        let r3 = save_note_step(
            Some(&mut mem),
            None,
            &h,
            "今の話メモしておいて",
            12_000,
            &mut log,
        )
        .unwrap();
        assert!(r3.contains("販路の相談"), "{r3}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
