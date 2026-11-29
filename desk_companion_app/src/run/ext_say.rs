//! r36・r103・r109・r117: 外のイベントを話す部分（どれを話すかを選ぶ・頼みの文と添えるものを組み立てる）。
//! 声を始める・LLM に頼むのは run の中

use super::*;

/// 待ち行列から話す 1 件を取る（`held` の間は期限切れを捨てるだけ）。取ったら見出しを記録に書く
pub(super) fn ext_take(
    live: Option<&mut LiveCfg>,
    held: bool,
    log: &mut Logger,
) -> Option<crate::ext::ExtEvent> {
    let x = live?.ext.as_mut()?;
    if x.gate.queued() == 0 {
        return None;
    }
    let t = x.clock.now();
    let (pick, dropped) = x.gate.take(t, held);
    x.drop_all(t, dropped, log);
    let ev = pick?;
    log.line(format!(
        "--- 外のイベントを話す（{}、{}、値 {}、{}）---",
        ev.source,
        ev.kind,
        ev.value,
        x.clock.hhmm(t)
    ));
    Some(ev)
}

/// 話す 1 件の頼みの文と決めた言い方、言い方の後ろに足す文
pub(super) struct ExtSay {
    /// LLM に渡す記録（天気・予定・続きの問いを添えたもの）
    pub record: String,
    /// LLM が使えないときの決めた言い方
    pub fixed: String,
    /// r109・r117: 決めた文で後ろに足すもの（夜のメール、まとめの話題）。LLM の頼みには入れない
    pub tail: Option<String>,
    /// 何か添えたら指を立てる
    pub finger: bool,
}

/// 記憶に数え、朝の一言なら天気予報・今日の予定・夜のメール・まとめの話題を添える。
/// まとめと夜のメールは、話すと決めたここで印を付ける（止めても言い直さない）
pub(super) fn ext_prepare(
    cfg: &mut Config,
    ev: &crate::ext::ExtEvent,
    now: u64,
    log: &mut Logger,
) -> ExtSay {
    let mut follow = None;
    if let Some(m) = cfg.memory.as_mut() {
        let mut notes = Vec::new();
        m.count_event(&ev.source, &mut notes);
        follow = m.follow_up(&ev.kind, &mut notes);
        notes.into_iter().for_each(|n| log.line(n));
    }
    let morning = ev.kind == "morning";
    // r103: 朝の一言には今日の天気予報を添える
    let wx = morning
        .then(|| cfg.weather.as_ref().and_then(|w| w.current(now)))
        .flatten();
    if wx.is_some() {
        log.line("朝の一言に天気予報を添えた（r103）".to_string());
    }
    // r103: 朝の一言には今日の予定（cal-bridge が書いたファイル）も添える
    let agenda = morning
        .then(|| {
            let unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let today =
                crate::memory::date_of(unix, crate::notice::local_offset_s().unwrap_or(9 * 3600));
            cfg.morning_agenda
                .as_deref()
                .and_then(|p| crate::ext::read_agenda(p, &today))
        })
        .flatten();
    if let Some(a) = agenda.as_ref() {
        log.line(format!(
            "朝の一言に今日の予定を添えた（{} 件、r103）",
            a.split('、').count()
        ));
    }
    let mut record =
        crate::ext::with_extras(&ev.llm_record(), wx, agenda.as_deref(), follow.as_deref());
    let mut fixed = ev.fallback.clone();
    let has_extras = wx.is_some() || agenda.is_some();
    let tail = if morning {
        morning_tail(cfg, log)
    } else {
        None
    };
    // r153: 長時間座りっぱなしでポモドーロが動いていなければ、1 日 1 回だけひとことを添える
    if let Some(l) = cfg.live.as_mut() {
        let pomo_idle = l.pomodoro.as_ref().is_some_and(|p| !p.running());
        if let Some(x) = l.ext.as_mut() {
            let today = crate::memory::date_of(x.clock.now(), x.clock.offset_s);
            if crate::ext::sitting_long_hint_due(
                &mut x.sitting_long_hint_day,
                &ev.kind,
                pomo_idle,
                &today,
            ) {
                crate::ext::append_sitting_long_hint(&mut record, &mut fixed);
                log.line("長時間の着席にポモドーロのひとことを添えた（r153）".to_string());
            }
        }
    }
    ExtSay {
        record,
        fixed,
        finger: has_extras || tail.is_some(),
        tail,
    }
}

/// r109: Grok Bot のまとめの high の題名、r117: 夜のあいだに取っておいたメールの知らせ（まとめより前）
fn morning_tail(cfg: &mut Config, log: &mut Logger) -> Option<String> {
    let mut tail = None;
    let radio_later = cfg
        .live
        .as_ref()
        .and_then(|l| l.radio.as_ref())
        .is_some_and(|r| !r.fired_today(r.clock.now()));
    let t = cfg
        .live
        .as_ref()
        .and_then(|l| l.ext.as_ref())
        .map(|x| x.clock.now());
    if let (Some(g), Some(t)) = (cfg.live.as_mut().and_then(|l| l.grokbot.as_mut()), t) {
        let mut notes = Vec::new();
        let m = g.take_morning(t, radio_later, &mut notes);
        notes.into_iter().for_each(|n| log.line(n));
        if let Some(text) = m.text {
            log.line(format!(
                "朝の一言にまとめの話題を添えた（{} 件、{}、r109）",
                m.n,
                log.said(&text)
            ));
            if let Some(mm) = cfg.memory.as_mut() {
                let mut notes = Vec::new();
                (0..m.n).for_each(|_| mm.count_event("grokbot", &mut notes));
                notes.into_iter().for_each(|n| log.line(n));
            }
            tail = Some(text);
        }
    }
    // 呼び名は LLM の頼みに入れない。話すと決めたここで空にする
    if let Some(text) = night_mail_morning(cfg.live.as_mut(), cfg.memory.as_mut(), log) {
        tail = Some(format!("{text}{}", tail.take().unwrap_or_default()));
    }
    tail
}
