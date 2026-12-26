//! 知らせ（作業の結果・ラジオ・夜のメール）を話す時の決まりと、窓のキー

use super::*;

/// r55: 話しかけに答え終えてから、ラジオの一言を始めるまでに空ける時間（ms）
pub const RADIO_AFTER_TALK_MS: u64 = 30_000;

/// r55: ラジオの一言を今は後に回す理由（無ければ話してよい）。知らせ・外のイベントと同じ抑制に従う
pub(super) fn radio_hold(
    l: &LiveCfg,
    t: i64,
    busy: bool,
    now: u64,
    last_talk_end: u64,
) -> Option<&'static str> {
    if busy {
        return Some("話しかけの途中か聞き取りの窓が開いている");
    }
    // r127: 朝の一言の続きなら、答えたばかりでも待たない（一続きに聞こえるように）
    let following = l.radio.as_ref().is_some_and(|r| r.following());
    if !following && last_talk_end > 0 && now < last_talk_end + RADIO_AFTER_TALK_MS {
        return Some("話しかけに答えたばかり");
    }
    // r107: ポモドーロの作業中は、集中中と同じく後に回す
    if l.pomodoro.as_ref().is_some_and(|p| p.quiet()) {
        return Some("ポモドーロの作業中");
    }
    if let Some(ic) = l.inbox.as_ref() {
        if ic
            .gate
            .quiet
            .is_some_and(|q| q.contains(ic.clock.hour(ic.clock.now())))
        {
            return Some("静かにする時間");
        }
        if ic.gate.muted(ic.clock.now()) {
            return Some("黙らせている");
        }
        if ic.gate.focus {
            return Some("集中中");
        }
    }
    if let Some(x) = l.ext.as_ref() {
        let off = l
            .radio
            .as_ref()
            .map(|r| r.offset_s)
            .or_else(|| l.evening.as_ref().map(|e| e.offset_s))
            .unwrap_or(x.gate.policy.offset_s);
        let min = ((t + off).rem_euclid(crate::notice::DAY_S) / 60) as u32;
        if x.gate.policy.quiet.is_some_and(|q| q.contains(min)) {
            return Some("外のイベントの夜間の無音");
        }
        if x.gate.queued() > 0 {
            return Some("外のイベントが待っている");
        }
    }
    None
}

/// r117: 夜のあいだのメールの知らせ（朝の一言が来なかった日）を今は後に回す理由（無ければ話してよい）。
/// `radio_hold` と同じ考え方: 話しかけの途中・答えたばかり・ポモドーロの作業中・静かにする時間・黙らせている・集中中・
/// 外のイベントの夜間の無音・外のイベントが待っている、に加えて、部屋が暗い間（`--ext-dark-policy thin`）も待つ。
/// `t` は外のイベントの時計の UNIX 秒
pub fn night_mail_hold(
    l: &LiveCfg,
    t: i64,
    busy: bool,
    now: u64,
    last_talk_end: u64,
) -> Option<&'static str> {
    if busy {
        return Some("話しかけの途中か聞き取りの窓が開いている");
    }
    if last_talk_end > 0 && now < last_talk_end + RADIO_AFTER_TALK_MS {
        return Some("話しかけに答えたばかり");
    }
    if l.pomodoro.as_ref().is_some_and(|p| p.quiet()) {
        return Some("ポモドーロの作業中");
    }
    if let Some(ic) = l.inbox.as_ref() {
        if ic
            .gate
            .quiet
            .is_some_and(|q| q.contains(ic.clock.hour(ic.clock.now())))
        {
            return Some("静かにする時間");
        }
        if ic.gate.muted(ic.clock.now()) {
            return Some("黙らせている");
        }
        if ic.gate.focus {
            return Some("集中中");
        }
    }
    if let Some(x) = l.ext.as_ref() {
        let p = &x.gate.policy;
        let min = ((t + p.offset_s).rem_euclid(crate::notice::DAY_S) / 60) as u32;
        if p.quiet.is_some_and(|q| q.contains(min)) {
            return Some("外のイベントの夜間の無音");
        }
        if x.gate.focus {
            return Some("ポモドーロの作業中");
        }
        if p.dark == crate::ext::DarkPolicy::Thin && x.gate.is_dark() {
            return Some("部屋が暗い間");
        }
        if x.gate.queued() > 0 {
            return Some("外のイベントが待っている");
        }
    }
    None
}

/// r117: 朝の一言が来なかった日に、夜のあいだのメールの知らせを話すと決める（空にする）。話す形は外のイベント
/// （source mail、kind mail_night、決めた言い方を fallback に入れる）。戻り値は（イベント, 件数。記憶に数える）
pub(super) fn night_mail_start(
    l: &mut LiveCfg,
    busy: bool,
    now: u64,
    last_talk_end: u64,
    log: &mut Logger,
) -> Option<(crate::ext::ExtEvent, u32)> {
    let x = l.ext.as_mut()?;
    let t = x.clock.now();
    let quiet = x.gate.policy.quiet;
    let nm = x.night_mail.as_mut()?;
    nm.held()?;
    let mut notes = Vec::new();
    nm.expire(t, &mut notes);
    notes.into_iter().for_each(|n| log.line(n));
    if !nm.due(t, quiet.as_ref()) {
        return None;
    }
    let why = night_mail_hold(l, t, busy, now, last_talk_end);
    let x = l.ext.as_mut()?;
    let nm = x.night_mail.as_mut()?;
    if let Some(w) = why {
        if nm.why != Some(w) {
            log.line(format!(
                "夜のメールの知らせ: {w}（{}）なので後に回す",
                x.clock.hhmm(t)
            ));
        }
        nm.why = Some(w);
        return None;
    }
    let m = nm.take_due(t, quiet.as_ref())?;
    log.line(format!(
        "--- 夜のメールの知らせを話す（朝の一言が来なかった。新着 {} 件・怪しい {} 件、{}、{}）---",
        m.new,
        m.suspicious,
        x.clock.hhmm(t),
        log.said(&m.text)
    ));
    let n = m.count();
    radio_mail_told(l);
    Some((night_mail_event(m.text), n))
}

/// r117: 話した夜のメールの知らせを、記憶に種類と件数だけ数える（1 件ごとに mail を 1 回。呼び名は渡さない）
pub(super) fn count_mail(mem: Option<&mut crate::memory::Memory>, n: u32, log: &mut Logger) {
    if let Some(m) = mem {
        let mut notes = Vec::new();
        (0..n).for_each(|_| m.count_event("mail", &mut notes));
        notes.into_iter().for_each(|x| log.line(x));
    }
}

/// r117: 朝の一言を話すと決めたときに、夜のあいだに取っておいたメールの知らせの決めた文を返す（空にする。記憶に件数を数える）
pub(super) fn night_mail_morning(
    l: Option<&mut LiveCfg>,
    mem: Option<&mut crate::memory::Memory>,
    log: &mut Logger,
) -> Option<String> {
    let l = l?;
    let x = l.ext.as_mut()?;
    let t = x.clock.now();
    let mut notes = Vec::new();
    let m = x.night_mail.as_mut()?.take_morning(t, &mut notes);
    notes.into_iter().for_each(|n| log.line(n));
    let m = m?;
    log.line(format!(
        "朝の一言に夜のメールの知らせを添えた（新着 {} 件・怪しい {} 件、{}、r117）",
        m.new,
        m.suspicious,
        log.said(&m.text)
    ));
    count_mail(mem, m.count(), log);
    radio_mail_told(l);
    Some(m.text)
}

/// r127: 夜のメールの知らせを話すと決めた。ラジオでは、ここまでのメールの知らせを重ねて数えない
fn radio_mail_told(l: &mut LiveCfg) {
    if let Some(r) = l.radio.as_mut() {
        let t = r.clock.now();
        r.mail_told(t);
    }
}

/// r127: 朝の一言（または朝の一言が来なかった日の夜のメールの知らせ）を話し終えた。
/// 今日のラジオの一言がまだなら、時刻の前でもすぐ後に続けて話す
pub(super) fn radio_follow(l: Option<&mut LiveCfg>, kind: &str, log: &mut Logger) {
    if !matches!(kind, "morning" | "mail_night") {
        return;
    }
    if let Some(r) = l.and_then(|l| l.radio.as_mut()) {
        let t = r.clock.now();
        if r.follow_next(t) {
            log.line(format!(
                "ラジオの一言（r127）: 朝の話の続きとして、このあとすぐ話す（{}）",
                r.clock.hhmm(t)
            ));
        }
    }
}

/// r117: 夜のあいだのメールの知らせを話すときの外のイベントの形
pub fn night_mail_event(text: String) -> crate::ext::ExtEvent {
    crate::ext::ExtEvent {
        source: "mail".into(),
        kind: "mail_night".into(),
        entity: "night-mail".into(),
        value: String::new(),
        prompt: String::new(),
        fallback: text,
        priority: crate::ext::Priority::Normal,
        quiet_exempted: false,
    }
}

/// r55: 決めた時刻を過ぎていれば、後に回す理由（`radio_hold`）が無いときだけ一言の文を組み立てて返す（今日の印も付ける）。
/// 戻り値は（文, 読んだまとめの話題の件数。記憶に数える）
pub(super) fn radio_start(
    l: &mut LiveCfg,
    busy: bool,
    now: u64,
    last_talk_end: u64,
    log: &mut Logger,
) -> Option<(String, usize)> {
    let rt = l.radio.as_ref()?.clock.now();
    if !l.radio.as_ref()?.due(rt) {
        return None;
    }
    let why = radio_hold(l, rt, busy, now, last_talk_end);
    let r = l.radio.as_mut()?;
    if let Some(w) = why {
        if r.held != Some(w) {
            log.line(format!(
                "ラジオの一言: {w}（{}）なので後に回す",
                r.clock.hhmm(rt)
            ));
        }
        r.held = Some(w);
        return None;
    }
    r.held = None;
    if let Some(e) = r.fired(rt) {
        log.line(e);
    }
    let mut src = r.sources(rt);
    let hhmm = r.clock.hhmm(rt);
    // r109: Grok Bot のまとめの残り（話し始めに印を付ける。止めても言い直さない）
    let digest = l.grokbot.as_mut().map(|g| {
        let mut notes = Vec::new();
        let part = g.take_radio(rt, &mut notes);
        notes.into_iter().for_each(|n| log.line(n));
        part
    });
    if let Some(d) = digest.as_ref() {
        src.digest = d.pieces.clone();
        src.digest_more = d.more;
    }
    let mut s = crate::radio::build_script(&src, &hhmm);
    // 今日のお薬・夜のふりかえりを声で替えてあれば、朝のうちに添える（聞き違いで替わっていても気づけるように）
    let others = schedule_targets(l, Some(crate::schedule::Target::Radio));
    if let Some(h) = l.schedule.as_ref().and_then(|x| x.heads_up(&others, 0, rt)) {
        log.line(format!("時刻の差し替え: 今日の替えた時刻を朝の一言に添える（{}）", log.said(&h)));
        s.push_str(&h);
    }
    let (titles, cal, mail) = src.counts();
    let n = |o: Option<usize>, v: usize| o.map(|_| v.to_string()).unwrap_or_else(|| "-".into());
    log.line(format!(
        "--- ラジオの一言（ON AIR、{hhmm}、予定名 {titles}・予定の知らせ {}・メールの知らせ {}・まとめの話題 {}、{}）---",
        n(src.cal_count, cal),
        n(src.mail_count, mail),
        digest
            .as_ref()
            .map(|d| format!("{}（ほか {}）", d.pieces.len(), d.more))
            .unwrap_or_else(|| "-".into()),
        log.said(&s)
    ));
    Some((s, src.digest.len()))
}

/// 使っている目当て（朝のまとめ・お薬・夜のふりかえりの順）。`but` は除く
fn schedule_targets(l: &LiveCfg, but: Option<crate::schedule::Target>) -> Vec<crate::schedule::Target> {
    use crate::schedule::Target;
    [
        (Target::Radio, l.radio.is_some()),
        (Target::Medicine, l.medicine.is_some()),
        (Target::Evening, l.evening.is_some()),
    ]
    .into_iter()
    .filter(|&(t, on)| on && Some(t) != but)
    .map(|(t, _)| t)
    .collect()
}

/// r155: 毎ループで夜のふりかえりの状態（見送り・会話割り込み停止・生成結果の回収）を進める。
pub(super) fn evening_tick(l: &mut LiveCfg, busy: bool, log: &mut Logger) {
    let quiet = l.ext.as_ref().and_then(|x| x.gate.policy.quiet);
    let Some(ev) = l.evening.as_mut() else {
        return;
    };
    let et = ev.clock.now();
    if busy && ev.is_generating() {
        ev.stop_job();
    }
    match ev.check_due(et, quiet) {
        crate::evening::DueVerdict::NotNow => {
            if ev.is_generating() {
                ev.stop_job();
            }
        }
        crate::evening::DueVerdict::GiveUp(why) => {
            log.line(format!("夜のふりかえり: 見送り（{why}）"));
            ev.give_up(et);
        }
        crate::evening::DueVerdict::Due => match ev.poll_job() {
            crate::evening::JobPoll::Ready(recap, note) => {
                if let Some(n) = note {
                    log.line(n);
                }
                ev.set_pending(recap);
            }
            crate::evening::JobPoll::Aborted(why) => {
                log.line(format!("夜のふりかえり: {why}"));
            }
            crate::evening::JobPoll::NoneOrRunning => {}
        },
    }
}

/// r155: 待機中に夜のふりかえりが対象かつ抑制理由が無ければ、バックグラウンド生成を始めるか、
/// 生成済みの文（LLM 無し/失敗時は定型文）を返す（発話開始時に今日の印を付ける）。
pub(super) fn evening_start(
    l: &mut LiveCfg,
    busy: bool,
    now: u64,
    last_talk_end: u64,
    mem: Option<&crate::memory::Memory>,
    morning_agenda: Option<&std::path::Path>,
    log: &mut Logger,
) -> Option<crate::evening::ReadyRecap> {
    let mut recap = evening_recap(l, busy, now, last_talk_end, mem, morning_agenda, log)?;
    // 明日の分を声で替えてあれば、ふりかえりの後ろに添える（聞き違いで替わっていても気づけるように）
    let et = l.evening.as_ref()?.clock.now();
    let all = schedule_targets(l, None);
    if let Some(h) = l.schedule.as_ref().and_then(|x| x.heads_up(&all, 1, et)) {
        log.line(format!("時刻の差し替え: 明日の替えた時刻を夜のふりかえりに添える（{}）", log.said(&h)));
        recap.text.push_str(&h);
    }
    Some(recap)
}

fn evening_recap(
    l: &mut LiveCfg,
    busy: bool,
    now: u64,
    last_talk_end: u64,
    mem: Option<&crate::memory::Memory>,
    morning_agenda: Option<&std::path::Path>,
    log: &mut Logger,
) -> Option<crate::evening::ReadyRecap> {
    let et = l.evening.as_ref()?.clock.now();
    let quiet = l.ext.as_ref().and_then(|x| x.gate.policy.quiet);
    match l.evening.as_ref()?.check_due(et, quiet) {
        crate::evening::DueVerdict::NotNow => return None,
        crate::evening::DueVerdict::GiveUp(why) => {
            log.line(format!("夜のふりかえり: 見送り（{why}）"));
            if let Some(ev) = l.evening.as_mut() {
                ev.give_up(et);
            }
            return None;
        }
        crate::evening::DueVerdict::Due => {}
    }

    if radio_hold(l, et, busy, now, last_talk_end).is_some() {
        if let Some(ev) = l.evening.as_mut() {
            ev.stop_job();
        }
        return None;
    }

    let ev = l.evening.as_mut()?;
    match ev.poll_job() {
        crate::evening::JobPoll::Ready(recap, note) => {
            if let Some(n) = note {
                log.line(n);
            }
            ev.set_pending(recap);
        }
        crate::evening::JobPoll::Aborted(why) => {
            log.line(format!("夜のふりかえり: {why}"));
        }
        crate::evening::JobPoll::NoneOrRunning => {}
    }
    if let Some(recap) = ev.take_pending() {
        if let Some(e) = ev.fired(et) {
            log.line(e);
        }
        log_evening_ready(&recap, log);
        return Some(recap);
    }
    if ev.is_generating() {
        return None;
    }
    if mem.is_some_and(crate::memory::Memory::has_job) {
        return None;
    }

    let today = crate::memory::date_of(et, ev.offset_s);
    let agenda = crate::evening::read_agenda_items(morning_agenda, &today);
    let (turns, mem_cal, mem_mail, pomodoro, summarizer) = match mem {
        Some(m) => {
            let st = m.store();
            let t = st.read_turns(&today).unwrap_or_default();
            let ext = st.read_ext(&today);
            (
                t,
                *ext.get("cal").unwrap_or(&0) as usize,
                *ext.get("mail").unwrap_or(&0) as usize,
                *ext.get("pomodoro").unwrap_or(&0) as usize,
                m.summarizer(),
            )
        }
        None => (Vec::new(), 0, 0, 0, None),
    };
    let (seen_cal, seen_mail) = ev.noticed_counts(et);
    let luna_note = ev.life_note().map(str::to_string);
    let counts = crate::evening::EveningCounts {
        cal_notices: seen_cal.max(mem_cal),
        mail_notices: seen_mail.max(mem_mail),
        pomodoro,
    };
    let watch_note = l
        .room_watch
        .as_ref()
        .and_then(crate::vision::RoomWatch::daily_summary);
    let mut life_parts = Vec::new();
    if let Some(lu) = luna_note {
        life_parts.push(lu);
    }
    if let Some(w) = watch_note {
        life_parts.push(w);
    }
    let combined_life = (!life_parts.is_empty()).then(|| life_parts.join("。"));
    let ev = l.evening.as_mut()?;

    if let Some(sum) = summarizer {
        ev.start_job_with_life(sum, &agenda, &turns, counts, combined_life.as_deref());
        if let Some(recap) = ev.take_pending() {
            if let Some(e) = ev.fired(et) {
                log.line(e);
            }
            log_evening_ready(&recap, log);
            return Some(recap);
        }
        return None;
    }

    let text = crate::evening::fallback_script(agenda.len(), turns.len(), counts);
    let recap = crate::evening::ReadyRecap {
        text,
        used_llm: false,
        agenda_count: agenda.len(),
        turn_count: turns.len(),
        counts,
    };
    if let Some(e) = ev.fired(et) {
        log.line(e);
    }
    log_evening_ready(&recap, log);
    Some(recap)
}

fn log_evening_ready(recap: &crate::evening::ReadyRecap, log: &mut Logger) {
    log.line(format!(
        "夜のふりかえり: 予定 {} 件・会話 {} 回 → {} 字（{}）",
        recap.agenda_count,
        recap.turn_count,
        recap.text.chars().count(),
        log.said(&recap.text)
    ));
}

/// 処理のメモリ（常駐の大きさ。`ps` で読む。読めなければ「-」）。
/// r20: 窓のキー F・M の働き。記録用の一言を返す。`busy`（話している・考えている）で M を押したら、今の声を止める印を立てる。
pub(super) fn gate_key(
    k: crate::notice::GateKey,
    l: &mut LiveCfg,
    busy: bool,
    cut_now: &mut bool,
) -> String {
    use crate::notice::GateKey;
    // r107: ポモドーロが使えるとき（既定。`--no-pomodoro` でないとき）の F は、ポモドーロを始める／止める（F の集中中 `focus` は触らない。作業の間は集中中と同じく
    // 知らせを話さない）。始めた・止めたの一言は、待っている間に話す
    if k == GateKey::Focus {
        if let Some(p) = l.pomodoro.as_mut() {
            let t = p.clock.now();
            return match p.toggle_key(t) {
                crate::pomodoro::Outcome::Started => format!(
                    "キー F: ポモドーロを始めた（{}、{}。作業の間は知らせ・ラジオの一言・外のイベントを控える）",
                    p.clock.hhmm(t),
                    p.status(t)
                ),
                _ => format!("キー F: ポモドーロを止めた（{}）", p.clock.hhmm(t)),
            };
        }
    }
    let Some(ic) = l.inbox.as_mut() else {
        if k == GateKey::Mute && busy {
            *cut_now = true;
            return "キー M: 今の声を止めた（知らせの置き場は無い）".into();
        }
        return format!(
            "キー {}: 知らせの置き場が無いので何もしない",
            if k == GateKey::Focus { "F" } else { "M" }
        );
    };
    let t = ic.clock.now();
    match k {
        GateKey::Focus => {
            if ic.gate.toggle_focus() {
                format!(
                    "キー F: 集中中にした（{}。知らせを話さない）",
                    ic.clock.hhmm(t)
                )
            } else {
                format!(
                    "キー F: 集中中をやめた（{}。知らせを話す）",
                    ic.clock.hhmm(t)
                )
            }
        }
        GateKey::Mute => match ic.gate.toggle_mute(t) {
            Some(u) => {
                if busy {
                    *cut_now = true;
                }
                format!(
                    "キー M: 黙らせた（{}〜{}。知らせを話さない{}）",
                    ic.clock.hhmm(t),
                    ic.clock.hhmm(u),
                    if busy { "。今の声を止める" } else { "" }
                )
            }
            None => format!("キー M: 黙らせるのをやめた（{}）", ic.clock.hhmm(t)),
        },
    }
}

/// r18: 音の出口を開く。開けなければ記録に残して None（声が届いてから開き直す。r17 までは黙って None にしていた）
/// r18・r20: 知らせ（`inbox`）を見に行く間隔と、読んだ印の片付けの時刻。
pub(super) struct InboxSched {
    pub(super) next_inbox_at: u64,
    pub(super) next_prune_at: i64,
    /// 後に回している理由（同じ理由を続けて記録しない）
    pub(super) held: Option<crate::notice::Verdict>,
}

impl Default for InboxSched {
    fn default() -> Self {
        InboxSched {
            next_inbox_at: 0,
            next_prune_at: i64::MIN,
            held: None,
        }
    }
}

/// 話すと決めた知らせ（1 件か、夜の分のまとめ）。
pub(super) struct NoticePick {
    pub(super) record: String,
    pub(super) fixed: String,
    pub(super) digest: bool,
    /// 名前と要約値（読んだ印を付けるため）
    pub(super) items: Vec<(String, String)>,
}

impl InboxSched {
    /// 読んだ印の片付け（起動時と 1 日ごと）をし、`free`（話しかけの途中でも聞き取りの窓の間でもない）で
    /// 間隔と話しかけの後の間が空いていれば、話す知らせを選ぶ。1 回に 1 件（夜の分はまとめて 1 回）
    pub(super) fn pick(
        &mut self,
        ic: &mut InboxCfg,
        now: u64,
        free: bool,
        last_talk_end: u64,
        log: &mut Logger,
    ) -> Option<NoticePick> {
        use crate::notice::Verdict;
        let t = ic.clock.now();
        // r20: 読んだ印の片付け（起動時と 1 日ごと。30 日より前で置き場にもう無い行だけ。数だけ記録）
        if t >= self.next_prune_at {
            self.next_prune_at = t + crate::notice::DAY_S;
            match ic.inbox.prune_at(t, false) {
                Ok(n) => log.line(format!(
                    "読んだ印の片付け: {n} 行を除いた（{} 日より前で置き場にもう無いもの。ほかのファイルは消さない）",
                    crate::notice::KEEP_DAYS
                )),
                Err(e) => log.line(format!("読んだ印の片付けをしなかった: {e}")),
            }
        }
        if !free || now < self.next_inbox_at || now < last_talk_end + ic.after_talk_ms {
            return None;
        }
        self.next_inbox_at = now + ic.every_ms;
        let v = ic.gate.verdict(t);
        let (items, skipped) = match v {
            Verdict::Digest | Verdict::One => ic.inbox.unread_at(t),
            _ => (Vec::new(), Vec::new()),
        };
        for (n, e) in skipped {
            log.line(format!("知らせを飛ばした（{n}: {e}）。読んだ印を付けた"));
        }
        let holding = matches!(v, Verdict::Quiet | Verdict::Muted | Verdict::Focus);
        if holding && self.held != Some(v) {
            log.line(format!(
                "{}（{}）なので、知らせは後に回す",
                v.label(),
                ic.clock.hhmm(t)
            ));
        }
        self.held = holding.then_some(v);
        let digest = v == Verdict::Digest;
        if digest && items.is_empty() {
            ic.gate.digest_done();
            log.line(format!(
                "夜が明けた（{}）。夜の分の知らせは無い",
                ic.clock.hhmm(t)
            ));
        }
        let items: Vec<crate::inbox::Item> = if digest {
            items
        } else {
            items.into_iter().take(1).collect()
        };
        if items.is_empty() {
            return None;
        }
        let (record, fixed) = if digest {
            log.line(format!(
                "--- 夜の分のまとめ（{}、{} 件: {}）---",
                ic.clock.hhmm(t),
                items.len(),
                items
                    .iter()
                    .map(|i| i.name.as_str())
                    .collect::<Vec<_>>()
                    .join("・")
            ));
            (
                crate::notice::digest_llm_message(&items),
                crate::notice::digest_fixed(&items),
            )
        } else {
            let it = &items[0];
            log.line(format!(
                "--- 知らせ（{}、重要度 {}、{}）---",
                it.name,
                it.importance.label(),
                ic.clock.hhmm(t)
            ));
            (crate::inbox::llm_message(it), crate::inbox::fixed_text(it))
        };
        Some(NoticePick {
            record,
            fixed,
            digest,
            items: items
                .iter()
                .map(|i| (i.name.clone(), i.key.clone()))
                .collect(),
        })
    }
}

#[cfg(test)]
mod pomodoro_tests {
    use super::*;

    fn live(p: Option<crate::pomodoro::Pomodoro>) -> LiveCfg {
        LiveCfg {
            mic: None,
            ep: EndpointConfig::default(),
            max_turns: None,
            inbox: None,
            wake: crate::wake::WakeGate::new(crate::wake::WakeCfg::default(), true),
            sim_button: Vec::new(),
            sim_keys: Vec::new(),
            ext: None,
            drop_trivial: None,
            trivial_acoustic: None,
            barge_in: None,
            radio: None,
            evening: None,
            story: None,
            early_end: None,
            fillers: None,
            early_reply: false,
            hold_fragments: false,
            llm_history: 0,
            barge_bc: None,
            listen_bc: None,
            delegate: None,
            pomodoro: p,
            timer: None,
            medicine: None,
            schedule: None,
            grokbot: None,
            mic_reopen: true,
            shiori_night: None,
            music: None,
            tone: None,
            touch: None,
            heard_doubt: None,
            room_watch: None,
        }
    }

    fn pomo() -> crate::pomodoro::Pomodoro {
        let clock = crate::notice::Clock::simulated(9 * 3600, (9, 0, 0), 1);
        let t = clock.now();
        crate::pomodoro::Pomodoro::new(Default::default(), clock, t).0
    }

    #[test]
    fn r127_radio_follows_the_morning_greeting_without_the_after_talk_wait() {
        let mut l = live(None);
        let clock = crate::notice::Clock::simulated(9 * 3600, (7, 5, 0), 1);
        l.radio = Some(crate::radio::Radio::new(8 * 60, clock, false));
        let mut log = Logger::new(None, Instant::now());
        // 話し終えたばかり（30 秒の待ちの中）
        assert_eq!(
            radio_hold(&l, 0, false, 10_000, 5_000),
            Some("話しかけに答えたばかり")
        );
        // 朝の一言以外では続けない
        radio_follow(Some(&mut l), "seat", &mut log);
        assert!(!l.radio.as_ref().unwrap().following());
        radio_follow(Some(&mut l), "morning", &mut log);
        assert!(l.radio.as_ref().unwrap().following());
        assert!(radio_hold(&l, 0, false, 10_000, 5_000).is_none());
        let t = l.radio.as_ref().unwrap().clock.now();
        assert!(l.radio.as_ref().unwrap().due(t), "08:00 の前でも話す");
    }

    #[test]
    fn key_f_is_focus_toggle_with_no_pomodoro() {
        // `--no-pomodoro`（pomodoro が None）のときの F は今までどおり集中中の切り替えだけ
        let mut l = live(None);
        let mut cut = false;
        let s = gate_key(crate::notice::GateKey::Focus, &mut l, false, &mut cut);
        assert!(s.contains("知らせの置き場が無いので何もしない"), "{s}");
        assert!(radio_hold(&l, 0, false, 100_000, 0).is_none());
        // 知らせの置き場があれば、F で集中中に入り、もう一度 F で戻る（置き場は読むだけ。無いパスでよい）
        let none = std::env::temp_dir().join("dc-r107-no-pomodoro-none");
        l.inbox = Some(InboxCfg {
            inbox: crate::inbox::Inbox::open(&none, &none.join("inbox-read.tsv")),
            every_ms: 1000,
            gate: crate::notice::NoticeGate::new(None, 0, None),
            clock: crate::notice::Clock::simulated(9 * 3600, (9, 0, 0), 1),
            after_talk_ms: 0,
        });
        let s = gate_key(crate::notice::GateKey::Focus, &mut l, false, &mut cut);
        assert!(s.contains("集中中にした"), "{s}");
        assert!(l.inbox.as_ref().unwrap().gate.focused());
        let s = gate_key(crate::notice::GateKey::Focus, &mut l, false, &mut cut);
        assert!(s.contains("集中中をやめた"), "{s}");
        assert!(!l.inbox.as_ref().unwrap().gate.focused());
    }

    #[test]
    fn key_f_default_starts_and_stops_pomodoro_and_work_holds_radio() {
        // 既定（ポモドーロが使える）の F はポモドーロを始める／止める。F の集中中そのものは切り替えない
        let mut l = live(Some(pomo()));
        let none = std::env::temp_dir().join("dc-r107-default-none");
        l.inbox = Some(InboxCfg {
            inbox: crate::inbox::Inbox::open(&none, &none.join("inbox-read.tsv")),
            every_ms: 1000,
            gate: crate::notice::NoticeGate::new(None, 0, None),
            clock: crate::notice::Clock::simulated(9 * 3600, (9, 0, 0), 1),
            after_talk_ms: 0,
        });
        assert!(
            !l.pomodoro.as_ref().unwrap().running(),
            "起動しただけでは動かない"
        );
        let mut cut = false;
        let s = gate_key(crate::notice::GateKey::Focus, &mut l, false, &mut cut);
        assert!(s.contains("ポモドーロを始めた"), "{s}");
        assert!(!l.inbox.as_ref().unwrap().gate.focused());
        let p = l.pomodoro.as_ref().unwrap();
        assert!(p.quiet() && p.has_cue());
        assert_eq!(
            radio_hold(&l, 0, false, 100_000, 0),
            Some("ポモドーロの作業中")
        );
        let s = gate_key(crate::notice::GateKey::Focus, &mut l, false, &mut cut);
        assert!(s.contains("ポモドーロを止めた"), "{s}");
        assert!(radio_hold(&l, 0, false, 100_000, 0).is_none());
        // M は今までどおり（話している間なら今の声を止める）
        let s = gate_key(crate::notice::GateKey::Mute, &mut l, true, &mut cut);
        assert!(cut, "{s}");
    }
}

#[cfg(all(test, unix))]
mod night_mail_tests {
    use super::*;
    use std::io::Write;

    const OFF: i64 = 9 * 3600;

    fn logger() -> Logger {
        Logger::new(None, Instant::now())
    }

    fn sock(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dc-r117-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join("ext.sock")
    }

    /// 夜間の無音 22:00-07:00 の外のイベント。時計は地域の `hms` から
    fn ext(tag: &str, hold: bool, hms: (u32, u32, u32), wait_min: i64) -> (ExtCfg, PathBuf) {
        let p = sock(tag);
        let pol = crate::ext::Policy {
            quiet: crate::ext::QuietSpan::parse("22:00-07:00"),
            offset_s: OFF,
            ..Default::default()
        };
        let x = ExtCfg {
            inlet: crate::ext::Inlet::listen(&p).unwrap(),
            gate: crate::ext::Gate::new(pol),
            clock: crate::notice::Clock::simulated(OFF, hms, 1),
            log: None,
            night_mail: hold.then(|| crate::nightmail::NightMail::new(wait_min, OFF)),
            sitting_long_hint_day: None,
            arrived: None,
        };
        (x, p)
    }

    fn send(p: &std::path::Path, lines: &[&str]) {
        let mut c = std::os::unix::net::UnixStream::connect(p).unwrap();
        for l in lines {
            writeln!(c, "{l}").unwrap();
        }
    }

    const NEW_TANAKA: &str = r#"{"source":"mail","kind":"mail_new","value":"田中","fallback":"田中さんからメールが来たよ。"}"#;
    const NEW_ANON: &str =
        r#"{"source":"mail","kind":"mail_new","value":"","fallback":"メールが来たよ。"}"#;
    const SUSP: &str = r#"{"source":"mail","kind":"mail_suspicious","value":"","fallback":"怪しいメールが来たよ。"}"#;
    const SEAT: &str =
        r#"{"source":"ha","kind":"seat","value":"on","fallback":"おかえり。","priority":"low"}"#;

    /// 届くまで受け取る（`n` 件）
    fn intake_n(
        x: &mut ExtCfg,
        mc: &mut Option<crate::mailcal::MailCal>,
        n: u32,
        log: &mut Logger,
    ) {
        let (mut seen, mut last) = (0u64, None);
        for _ in 0..200 {
            x.intake(0, &mut seen, &mut last, None, None, mc.as_mut(), log);
            let held = x
                .night_mail
                .as_ref()
                .and_then(|m| m.held())
                .map_or(0, |h| h.count());
            let got = held
                + x.gate.queued() as u32
                + mc.as_ref().map_or(0, |m| m.mail.new + m.mail.suspicious);
            if got >= n {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("届かない");
    }

    fn mailcal() -> Option<crate::mailcal::MailCal> {
        let mut m = crate::mailcal::MailCal::new(None);
        m.offset_s = OFF;
        Some(m)
    }

    #[test]
    fn quiet_mail_is_held_not_dropped_and_mailcal_still_counts() {
        let (mut x, p) = ext("hold", true, (23, 0, 0), 120);
        let mut log = logger();
        let mut mc = mailcal();
        send(&p, &[NEW_TANAKA, NEW_ANON, SUSP, SEAT]);
        // 3 件のメールは取っておき、座席は今までどおり待ち行列へ（無音で捨てる）
        for _ in 0..200 {
            let (mut seen, mut last) = (0u64, None);
            x.intake(0, &mut seen, &mut last, None, None, mc.as_mut(), &mut log);
            if x.gate.queued() > 0
                && x.night_mail
                    .as_ref()
                    .unwrap()
                    .held()
                    .is_some_and(|h| h.count() == 3)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let h = x.night_mail.as_ref().unwrap().held().unwrap().clone();
        assert_eq!((h.new, h.suspicious), (2, 1));
        assert_eq!(h.names, vec!["田中".to_string()]);
        assert!(h.others);
        assert_eq!(x.gate.queued(), 1, "メールは待ち行列に入れない");
        let (pick, dropped) = x.gate.take(x.clock.now(), false);
        assert!(pick.is_none());
        assert!(matches!(&dropped[..], [crate::ext::Verdict::Dropped(e, _)] if e.kind == "seat"));
        // mailcal の今日の数えは今までどおり届いた日の分に入る（取っておいても増やさず減らさない）
        let m = mc.as_ref().unwrap();
        assert_eq!((m.mail.new, m.mail.suspicious), (2, 1));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn flag_off_drops_as_before() {
        let (mut x, p) = ext("off", false, (23, 0, 0), 120);
        let mut log = logger();
        let mut mc = mailcal();
        send(&p, &[NEW_TANAKA, SUSP]);
        intake_n(&mut x, &mut mc, 4, &mut log);
        assert_eq!(x.gate.queued(), 2);
        let (pick, dropped) = x.gate.take(x.clock.now(), false);
        assert!(pick.is_none());
        assert_eq!(dropped.len(), 2);
        x.drop_all(x.clock.now(), dropped, &mut log);
        assert!(x.night_mail.is_none());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn daytime_mail_is_not_held() {
        let (mut x, p) = ext("day", true, (12, 0, 0), 120);
        let mut log = logger();
        let mut mc = None;
        send(&p, &[NEW_TANAKA]);
        intake_n(&mut x, &mut mc, 1, &mut log);
        assert!(x.night_mail.as_ref().unwrap().held().is_none());
        let (pick, _) = x.gate.take(x.clock.now(), false);
        assert_eq!(pick.unwrap().kind, "mail_new", "昼は今までどおり話す");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn mail_queued_before_quiet_then_dropped_for_quiet_is_held() {
        // 22 時前に待ち行列に入り、無音の時間に順番が来て「夜間の無音」で捨てる形のもの
        let (mut x, p) = ext("late", true, (23, 0, 0), 120);
        let mut log = logger();
        let ev = crate::ext::ExtEvent::parse(NEW_TANAKA).unwrap();
        let t = x.clock.now();
        x.dropped(t, &ev, "夜間の無音の時間なので捨てた", &mut log);
        assert_eq!(x.night_mail.as_ref().unwrap().held().unwrap().new, 1);
        // ほかの理由で捨てたものは取っておかない
        x.dropped(t, &ev, "1 時間の上限に達したので捨てた", &mut log);
        assert_eq!(x.night_mail.as_ref().unwrap().held().unwrap().new, 1);
        let _ = std::fs::remove_file(&p);
    }

    fn live_with(x: ExtCfg) -> LiveCfg {
        let mut l = hold_tests_live();
        l.ext = Some(x);
        l
    }

    fn hold_tests_live() -> LiveCfg {
        LiveCfg {
            mic: None,
            ep: EndpointConfig::default(),
            max_turns: None,
            inbox: None,
            wake: crate::wake::WakeGate::new(crate::wake::WakeCfg::default(), true),
            sim_button: Vec::new(),
            sim_keys: Vec::new(),
            ext: None,
            drop_trivial: None,
            trivial_acoustic: None,
            barge_in: None,
            radio: None,
            evening: None,
            story: None,
            early_end: None,
            fillers: None,
            early_reply: false,
            hold_fragments: false,
            llm_history: 0,
            barge_bc: None,
            listen_bc: None,
            delegate: None,
            pomodoro: None,
            timer: None,
            medicine: None,
            schedule: None,
            grokbot: None,
            mic_reopen: true,
            shiori_night: None,
            music: None,
            tone: None,
            touch: None,
            heard_doubt: None,
            room_watch: None,
        }
    }

    /// 9:30 の時計で、ゆうべ 23 時のメールを取っておいた形
    fn morning_live(tag: &str, wait_min: i64) -> LiveCfg {
        let (mut x, _) = ext(tag, true, (9, 30, 0), wait_min);
        let t = x.clock.now();
        let q = x.gate.policy.quiet.unwrap();
        let mut notes = Vec::new();
        let nm = x.night_mail.as_mut().unwrap();
        assert!(nm.hold(
            t - 10 * 3600 - 1800,
            &q,
            "mail",
            "mail_new",
            "田中",
            &mut notes
        ));
        assert!(nm.hold(t - 4 * 3600, &q, "mail", "mail_new", "佐藤", &mut notes));
        assert!(nm.hold(t - 4 * 3600, &q, "mail", "mail_suspicious", "", &mut notes));
        live_with(x)
    }

    #[test]
    fn wait_conditions() {
        let mut l = morning_live("wait", 120);
        let t = l.ext.as_ref().unwrap().clock.now();
        assert!(night_mail_hold(&l, t, false, 100_000, 0).is_none());
        assert!(night_mail_hold(&l, t, true, 100_000, 0).is_some(), "会話中");
        assert_eq!(
            night_mail_hold(&l, t, false, 100_000, 90_000),
            Some("話しかけに答えたばかり")
        );
        // 夜間の無音の中（ゆうべ 23 時）
        assert_eq!(
            night_mail_hold(&l, t - 10 * 3600 - 1800, false, 100_000, 0),
            Some("外のイベントの夜間の無音")
        );
        // ポモドーロの作業中（外のイベントの印）
        l.ext.as_mut().unwrap().gate.focus = true;
        assert_eq!(
            night_mail_hold(&l, t, false, 100_000, 0),
            Some("ポモドーロの作業中")
        );
        l.ext.as_mut().unwrap().gate.focus = false;
        // 黙らせている・集中中（知らせの gate）
        let none = std::env::temp_dir().join("dc-r117-none");
        let mut gate = crate::notice::NoticeGate::new(None, 0, None);
        gate.focus = true;
        l.inbox = Some(InboxCfg {
            inbox: crate::inbox::Inbox::open(&none, &none.join("inbox-read.tsv")),
            every_ms: 1000,
            gate,
            clock: crate::notice::Clock::simulated(OFF, (9, 30, 0), 1),
            after_talk_ms: 0,
        });
        assert_eq!(night_mail_hold(&l, t, false, 100_000, 0), Some("集中中"));
        let ic = l.inbox.as_mut().unwrap();
        ic.gate.focus = false;
        let now = ic.clock.now();
        ic.gate.toggle_mute(now);
        assert_eq!(
            night_mail_hold(&l, t, false, 100_000, 0),
            Some("黙らせている")
        );
        l.inbox = None;
        // 部屋が暗い間（thin のとき）
        let x = l.ext.as_mut().unwrap();
        x.gate.policy.dark = crate::ext::DarkPolicy::Thin;
        let dark = crate::ext::ExtEvent::parse(
            r#"{"source":"ha","kind":"context","entity":"light.desk","value":"dark","fallback":"暗い。"}"#,
        )
        .unwrap();
        x.gate.offer(dark, t, None);
        assert_eq!(
            night_mail_hold(&l, t, false, 100_000, 0),
            Some("部屋が暗い間")
        );
        // 待っているあいだは話さず、取っておいたまま
        let mut log = logger();
        assert!(night_mail_start(&mut l, false, 100_000, 0, &mut log).is_none());
        assert!(l
            .ext
            .as_ref()
            .unwrap()
            .night_mail
            .as_ref()
            .unwrap()
            .held()
            .is_some());
    }

    #[test]
    fn no_morning_speaks_at_first_free_time_once() {
        let mut log = logger();
        // 待つ時間（120 分）の中の 9:30 では、空いていても話さない（朝の一言を待つ）
        let mut l = morning_live("due-wait", 180);
        assert!(night_mail_start(&mut l, false, 100_000, 0, &mut log).is_none());
        assert!(l
            .ext
            .as_ref()
            .unwrap()
            .night_mail
            .as_ref()
            .unwrap()
            .held()
            .is_some());
        // 120 分を過ぎた 9:30。話しかけの途中なら待ち、空いたら 1 回だけ
        let mut l = morning_live("due", 120);
        assert!(night_mail_start(&mut l, true, 100_000, 0, &mut log).is_none());
        let (ev, n) = night_mail_start(&mut l, false, 100_000, 0, &mut log).unwrap();
        assert_eq!(n, 3);
        assert_eq!(
            (ev.source.as_str(), ev.kind.as_str()),
            ("mail", "mail_night")
        );
        assert_eq!(
            ev.fallback,
            "夜のあいだにメールが2件来てたよ。田中さん、佐藤さんから。怪しいメールの知らせも1件あったよ。開かないでね。"
        );
        assert_eq!(notice_label(&ev.source, &ev.kind), Some("メールの知らせ"));
        assert!(
            night_mail_start(&mut l, false, 100_000, 0, &mut log).is_none(),
            "二度話さない"
        );
        // 朝の一言にも、もう足さない
        assert!(night_mail_morning(Some(&mut l), None, &mut log).is_none());
    }

    #[test]
    fn morning_takes_it_counts_only_in_memory_and_goes_to_history() {
        let mut log = logger();
        let mut l = morning_live("morning", 120);
        let d = std::env::temp_dir().join(format!("dc-r117-mem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut notes = Vec::new();
        let mut mem = crate::memory::Memory::open(
            &d,
            None,
            OFF,
            Some("2026-11-12".into()),
            false,
            &mut notes,
        )
        .unwrap();
        let text = night_mail_morning(Some(&mut l), Some(&mut mem), &mut log).unwrap();
        assert!(
            text.starts_with("夜のあいだにメールが2件来てたよ。田中さん、佐藤さんから。"),
            "{text}"
        );
        // 二度話さない（朝の一言の二度目も、空いた時も）
        assert!(night_mail_morning(Some(&mut l), Some(&mut mem), &mut log).is_none());
        assert!(night_mail_start(&mut l, false, 100_000, 0, &mut log).is_none());
        // 記憶には種類と件数だけ（呼び名・文は入らない）
        let ext = std::fs::read_to_string(d.join("ext/2026-11-12.json")).unwrap();
        let v: std::collections::BTreeMap<String, u64> = serde_json::from_str(&ext).unwrap();
        assert_eq!(v.values().sum::<u64>(), 3, "{ext}");
        assert_eq!(v.len(), 1, "{ext}");
        for f in walk(&d) {
            let b = std::fs::read_to_string(&f).unwrap_or_default();
            assert!(
                !b.contains("田中") && !b.contains("佐藤"),
                "{}",
                f.display()
            );
        }
        // 話した朝の一言（後ろに足した文ごと）を前のやり取りに足すと、続けて「誰から？」に答えられる
        let mut h = ConvHistory::default();
        h.push_notice("朝のあいさつ", &format!("おはよう。{text}"), 1_000, 40);
        let c = h.current(2_000);
        assert!(c[0].1.contains("田中さん"), "{c:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn walk(d: &std::path::Path) -> Vec<PathBuf> {
        let mut v = Vec::new();
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                v.extend(walk(&p));
            } else {
                v.push(p);
            }
        }
        v
    }
}

#[cfg(test)]
mod evening_tests {
    use super::*;

    const OFF: i64 = 9 * 3600;

    fn live_with_evening(hms: (u32, u32, u32), at_min: u32) -> LiveCfg {
        let clock = crate::notice::Clock::simulated(OFF, hms, 1);
        let ev = crate::evening::EveningRecap::new(at_min, OFF, clock, None);
        LiveCfg {
            mic: None,
            ep: EndpointConfig::default(),
            max_turns: None,
            inbox: None,
            wake: crate::wake::WakeGate::new(crate::wake::WakeCfg::default(), true),
            sim_button: Vec::new(),
            sim_keys: Vec::new(),
            ext: None,
            drop_trivial: None,
            trivial_acoustic: None,
            barge_in: None,
            radio: None,
            evening: Some(ev),
            story: None,
            early_end: None,
            fillers: None,
            early_reply: false,
            hold_fragments: false,
            llm_history: 0,
            barge_bc: None,
            listen_bc: None,
            delegate: None,
            pomodoro: None,
            timer: None,
            medicine: None,
            schedule: None,
            grokbot: None,
            mic_reopen: true,
            shiori_night: None,
            music: None,
            tone: None,
            touch: None,
            heard_doubt: None,
            room_watch: None,
        }
    }

    #[test]
    fn evening_without_memory_speaks_fallback_once_unless_held() {
        let mut log = Logger::new(None, Instant::now());
        let mut l = live_with_evening((21, 35, 0), crate::evening::DEFAULT_AT_MIN);

        // 会話中は保留して生成・発話しない
        assert!(evening_start(&mut l, true, 100_000, 0, None, None, &mut log).is_none());
        // 話しかけ直後（30秒以内）も保留
        assert!(evening_start(&mut l, false, 15_000, 10_000, None, None, &mut log).is_none());

        // 制約が無ければ定型文を 1 回だけ返し、同日 2 回目は出ない
        let first = evening_start(&mut l, false, 100_000, 0, None, None, &mut log)
            .expect("1回目は発話できる");
        assert!(!first.used_llm);
        assert_eq!(first.text, "今日もおつかれさま。ゆっくり休んでね。");
        assert!(evening_start(&mut l, false, 100_500, 0, None, None, &mut log).is_none());
    }

    #[test]
    fn evening_adds_tomorrows_changed_times() {
        use crate::schedule::{Slot, Slots};
        let mut log = Logger::new(None, Instant::now());
        let mut l = live_with_evening((21, 35, 0), crate::evening::DEFAULT_AT_MIN);
        let clock = crate::notice::Clock::simulated(OFF, (21, 35, 0), 1);
        let t = clock.now();
        let (mut sc, _) = crate::schedule::Overrides::new(clock, None);
        let slot = |base, range| {
            Some(Slot {
                base,
                range,
                done_today: false,
            })
        };
        let slots = Slots {
            medicine: None,
            radio: None,
            evening: slot(21 * 60 + 30, (17 * 60, 22 * 60 + 30)),
        };
        // 明日のふりかえりだけ替える（使っていないお薬は替えても言わない）
        let ask = crate::schedule::parse("明日の夜のふりかえりを22時にして").unwrap();
        crate::schedule::answer(&mut sc, ask, slots, t);
        l.schedule = Some(sc);
        let r = evening_start(&mut l, false, 100_000, 0, None, None, &mut log).expect("話せる");
        assert_eq!(
            r.text,
            "今日もおつかれさま。ゆっくり休んでね。明日は夜のふりかえりを22時にしてあるよ。"
        );
    }

    #[test]
    fn evening_gives_up_when_ext_quiet_window_begins() {
        let mut log = Logger::new(None, Instant::now());
        let mut l = live_with_evening((22, 0, 0), crate::evening::DEFAULT_AT_MIN);
        let d = std::env::temp_dir().join(format!("dc-r155-quiet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let sock = d.join("ext.sock");
        let pol = crate::ext::Policy {
            quiet: crate::ext::QuietSpan::parse("22:00-07:00"),
            offset_s: OFF,
            ..Default::default()
        };
        l.ext = Some(ExtCfg {
            inlet: crate::ext::Inlet::listen(&sock).unwrap(),
            gate: crate::ext::Gate::new(pol),
            clock: crate::notice::Clock::simulated(OFF, (22, 0, 0), 1),
            log: None,
            night_mail: None,
            sitting_long_hint_day: None,
            arrived: None,
        });

        evening_tick(&mut l, false, &mut log);
        assert!(evening_start(&mut l, false, 100_000, 0, None, None, &mut log).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
