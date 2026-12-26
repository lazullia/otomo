//! 話しかけを待っている間（`Phase::Waiting`）の 1 回分。チャットの回の戻し・知らせ・外のイベント・ラジオ・夜のふりかえり・
//! 調べもの・あいづち・下見の聞き取り・マイクの区切り（話し始め・息継ぎ・話し終え）

use super::*;

/// 待っている間に触る、`run` の持ち物
pub(super) struct Wait<'a> {
    pub cfg: &'a mut Config,
    pub voice: &'a mut dyn VoiceSource,
    pub log: &'a mut Logger,
    pub phase: &'a mut Phase,
    pub turn: &'a mut Turn,
    pub reply: &'a mut String,
    pub last_error: &'a mut Option<(String, u64)>,
    pub c: &'a mut Conductor,
    pub pb: &'a mut Option<StreamPlayback>,
    pub out: &'a mut OutSlot,
    pub lip: &'a mut StreamLip,
    pub idx: &'a mut usize,
    pub ambient: &'a mut Ambient,
    pub cut_now: &'a mut bool,
    pub listen_bc_play: &'a mut Option<crate::audio_out::Playback>,
    pub last_talk_end: u64,
    pub last_voice_warm: &'a mut Option<u64>,
    pub dg_ready: &'a mut Option<crate::delegate::Found>,
    pub dg_asked: &'a mut Option<(crate::delegate::Found, u64)>,
    pub dg_want: &'a mut Option<(u64, String)>,
    pub dg_from_probe: &'a mut bool,
    pub pomo_now: &'a mut Option<&'static str>,
    pub digest_tail: &'a mut Option<String>,
    pub dg_tail: &'a mut Option<String>,
    pub bc_wake: &'a mut bool,
    pub bc_first_seq: &'a mut Option<u64>,
    pub bc_wait: &'a mut Option<desk_companion_proto::audio::AudioBuffer>,
    pub think_from: &'a mut u64,
    pub spec: &'a mut Option<(String, u64)>,
    pub mic_retry_at: &'a mut u64,
    pub last_title: &'a mut u64,
    pub ext_now: &'a mut Option<crate::ext::ExtEvent>,
    pub conv_hist: &'a mut ConvHistory,
    pub story_now: &'a mut bool,
    pub script_now: &'a mut bool,
    pub radio_now: &'a mut bool,
    pub prep: &'a mut Option<Prep>,
    pub notice_digest: &'a mut bool,
    pub notice: &'a mut Option<Vec<(String, String)>>,
    pub last_voice: &'a mut Option<(u64, f32)>,
    pub inbox_sched: &'a mut InboxSched,
    pub evening_now: &'a mut bool,
    pub chat_ev: &'a mut Option<RecEvent>,
    pub barge_tail: &'a mut Option<String>,
    pub rec: Option<&'a RecWorker>,
    pub llm: Option<&'a ReplyWorker>,
    pub t0: Instant,
    pub now: u64,
    pub hist_n: usize,
    pub story_look: &'a StoryLook,
    pub sleepy: &'a SleepyClock,
    pub script_busy: bool,
    pub draining: Option<u64>,
    pub touch_due: &'a mut Option<crate::touch::Reaction>,
    pub watch_due: &'a mut Option<String>,
    pub last_dg: &'a mut Option<(String, String, u64)>,
}

pub(super) fn step(x: Wait<'_>) -> Flow {
    let Wait {
        cfg,
        voice,
        log,
        phase,
        turn,
        reply,
        last_error,
        c,
        pb,
        out,
        lip,
        idx,
        ambient,
        cut_now,
        listen_bc_play,
        last_talk_end,
        last_voice_warm,
        dg_ready,
        dg_asked,
        dg_want,
        dg_from_probe,
        pomo_now,
        digest_tail,
        dg_tail,
        bc_wake,
        bc_first_seq,
        bc_wait,
        think_from,
        spec,
        mic_retry_at,
        last_title,
        ext_now,
        conv_hist,
        story_now,
        script_now,
        radio_now,
        prep,
        notice_digest,
        notice,
        last_voice,
        inbox_sched,
        evening_now,
        chat_ev,
        barge_tail,
        rec,
        llm,
        t0,
        now,
        hist_n,
        story_look,
        sleepy,
        script_busy,
        draining,
        touch_due,
        watch_due,
        last_dg,
    } = x;
    let now_ms = || t0.elapsed().as_millis() as u64;
    // チャットの回が返事をせずに終わった（呼びかけだけ・忘れて の聞き返しなど以外の、捨てる道）ときも、ここで戻す
    if crate::discord_audio::chat_turn() {
        crate::discord_audio::set_chat_turn(false);
        log.line("Discord のチャット: 返事をせずに終えた".into());
    }
    // r97: 部屋の暗さを見る（明るくなったら、おやすみモードを途中でやめる）
    if let Some(l) = cfg.live.as_mut() {
        let dark = l.ext.as_ref().is_some_and(|x| x.gate.is_dark());
        if let Some(n) = l.story.as_mut().and_then(|s| s.observe_dark(dark, now)) {
            log.line(n);
        }
    }
    let story_busy = cfg
        .live
        .as_ref()
        .and_then(|l| l.story.as_ref())
        .is_some_and(|s| s.active());
    if let Some(l) = cfg.live.as_mut().filter(|l| l.mic.is_none()) {
        if now >= *mic_retry_at {
            *mic_retry_at = now + 3_000;
            match LiveMic::open_default(l.ep) {
                Ok(m) => {
                    log.line(format!("マイクが見つかった: {}", m.describe));
                    l.mic = Some(m);
                }
                Err(e) if last_error.is_none() => {
                    log.line(format!("マイクを待っている: {e}"));
                    *last_error = Some((e, now));
                }
                Err(e) => *last_error = Some((e, now)),
            }
        }
    }
    // r18: 作業の結果の知らせ。待っていて、話しかけの途中でなく、答え終えて少したっているときだけ。1 回に 1 件
    let in_speech = cfg
        .live
        .as_ref()
        .and_then(|l| l.mic.as_ref())
        .is_some_and(|m| m.in_speech());
    // r54: 割り込みで止めた声の残りを受け流している間は、自分から話し始めない（--barge-in のときだけ起こる）
    let draining_now = draining.is_some();
    // r19: 聞き取りの窓が過ぎたら閉じる（話している途中は閉じない）
    let wake_open = match cfg.live.as_mut() {
        Some(l) => {
            if l.wake.tick(now, in_speech) {
                log.line("聞き取りの窓を閉じた（呼びかけで聞き始める形に戻る）".into());
            }
            l.wake.is_open()
        }
        None => false,
    };
    // Discord のチャットの文。話しかけの途中・割り込みの残り・おやすみモードの間は待つ。
    // 聞き取った文と同じ道で返事を決め（記憶・作業の頼みも同じ）、声は作らずに文字で返す
    if !in_speech && !draining_now && !story_busy && *idx >= cfg.inputs.len() {
        if let Some(t) = crate::discord_audio::take_chat() {
            crate::discord_audio::set_chat_turn(true);
            *turn = Turn::default();
            lip.wipe();
            *cut_now = false;
            turn.timing.mark(Mark::SpeechEnd, now);
            log.line(format!(
                "--- Discord のチャット（{} 字）---",
                t.chars().count()
            ));
            *chat_ev = Some(RecEvent::Heard(Ok(t), 0));
            *pb = None;
            *phase = Phase::Recognizing;
            return Flow::Next;
        }
    }
    let own_cue = if !in_speech && !wake_open && !draining_now {
        take_own_cue(cfg.live.as_mut(), story_busy, sleepy, log)
    } else {
        None
    };
    if let Some(q) = own_cue {
        (*turn, *pb) = own_start(
            cfg.live.as_mut(),
            lip,
            cut_now,
            out,
            cfg.expect_rate,
            now,
            log,
        );
        *pomo_now = Some(q.what());
        turn.timing.mark(Mark::Recognized, now);
        fixed_look(turn, c, q.feeling, q.hand, now);
        ambient.nod();
        if q.from == CueFrom::Med {
            if let Some(l) = cfg.live.as_mut() {
                l.wake.button(now, false);
            }
        }
        let head = q.head(cfg.live.as_ref(), log);
        log.line(head);
        *reply = q.text;
        begin_voice(voice, reply, log, now, last_error);
        *phase = Phase::Speaking;
        return Flow::Next;
    }
    let own = touch_due
        .take()
        .map(|r| ("なでる・つつく", r.kind.label(), r.text.to_string(), r.feeling))
        .or_else(|| {
            watch_due
                .take()
                .map(|t| ("部屋見守り", "部屋の様子", t, desk_companion_proto::look::Emotion::Calm))
        });
    if let Some((what, label, text, feeling)) = own {
        let hold = if in_speech || draining_now || story_busy || script_busy {
            Some("聞いている・話している途中")
        } else {
            cfg.live.as_ref().and_then(|l| bc_hold(l, true))
        };
        if let Some(why) = hold {
            log.line(format!("{what}（{label}）: {why}なので返さない"));
        } else {
            if let Some(l) = cfg.live.as_mut() {
                l.wake.close();
            }
            (*turn, *pb) = own_start(
                cfg.live.as_mut(),
                lip,
                cut_now,
                out,
                cfg.expect_rate,
                now,
                log,
            );
            turn.timing.mark(Mark::Recognized, now);
            fixed_look(turn, c, feeling, None, now);
            log.line(format!(
                "--- {what}（{label}、{}）: {} ---",
                feeling.label(),
                log.said(&text)
            ));
            *reply = text;
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
    }
    // r159: iPad で選んだ台本の読み上げ（自分で選んで始めたものなので、静かな時間でも読む）。
    // 話しかけの途中・割り込みの残り・調べものの待ちのときは待つ。文は記録に書かない（番号と字数だけ）
    let script_next = if !in_speech && !draining_now {
        let busy = dg_asked.is_some() || dg_ready.is_some();
        cfg.script_read.as_mut().and_then(|s| s.want(now, busy))
    } else {
        None
    };
    if let Some(nx) = script_next {
        (*turn, *pb) = own_start(
            cfg.live.as_mut(),
            lip,
            cut_now,
            out,
            cfg.expect_rate,
            now,
            log,
        );
        *script_now = true;
        turn.timing.mark(Mark::Recognized, now);
        fixed_look(turn, c, Emotion::Calm, None, now);
        *reply = match nx {
            crate::script_read::Next::Seg { text, index, total } => {
                log.line(format!(
                    "--- {}（r159）: {index} / {total} 段落（{} 字）---",
                    crate::script_read::LABEL,
                    text.chars().count()
                ));
                voice.arm_join(true);
                text
            }
            crate::script_read::Next::Say(t) => {
                log.line(format!(
                    "--- {}（r159）: 決めた一言「{t}」---",
                    crate::script_read::LABEL
                ));
                t.to_string()
            }
        };
        begin_voice(voice, reply, log, now, last_error);
        *phase = Phase::Speaking;
        return Flow::Next;
    }
    // 自分から話すものを後に回す間（話しかけの途中・聞き取りの窓・割り込みの残り・お話・調べものの待ち）。
    // 外のイベント・夜のメール・知らせで同じ（この先で変わらない: 調べものを取ったら continue する）
    let held = in_speech
        || wake_open
        || draining_now
        || story_busy
        || script_busy
        || dg_asked.is_some()
        || dg_ready.is_some();
    // r36: 外からのイベント。後に回す間は待つ（TTL まで）
    let ext_pick = ext_take(cfg.live.as_mut(), held, log);
    // r81・r83: 裏の調べものの結果を話す。話しかけの途中・割り込みの残りを受け流している間は待つ（窓が開いていても話す）。
    // まとめを先に頼んであれば（r83）、その返事を待つだけ
    let dg_now = if !in_speech && !draining_now && ext_pick.is_none() {
        match (dg_asked.take(), dg_ready.take()) {
            (Some((f, at)), _) => Some((f, Some(at))),
            (None, Some(f)) => Some((f, None)),
            _ => None,
        }
    } else {
        None
    };
    if let Some((f, asked_at)) = dg_now {
        (*turn, *pb) = own_start(
            cfg.live.as_mut(),
            lip,
            cut_now,
            out,
            cfg.expect_rate,
            now,
            log,
        );
        turn.hand = Hand::Finger;
        log.line(format!(
            "--- 調べものの結果を話す（{}、結果 {} 字、{} ms{}）---",
            log.said(&f.query),
            f.result.chars().count(),
            f.ms,
            match asked_at {
                Some(at) =>
                    format!("、まとめは {} ms 前に頼んだ", now_ms().saturating_sub(at)),
                None => String::new(),
            }
        ));
        if let Some(l) = cfg.live.as_mut() {
            l.wake.button(now, false);
        }
        let asked = asked_at.is_some()
            || (!f.result.is_empty()
                && llm.is_some_and(|l| {
                    l.submit_with_memory(
                        &crate::delegate::prompt_for(&f),
                        None,
                    )
                }));
        if asked {
            if !f.result.is_empty() {
                *last_dg = Some((f.query.clone(), f.result.clone(), now));
            }
            *dg_tail = crate::delegate::from_wiki(&f.result).then(|| crate::delegate::WIKI_TAIL.to_string());
            *think_from = asked_at.unwrap_or_else(now_ms);
            *phase = Phase::Thinking;
        } else {
            *reply = crate::delegate::NOT_FOUND.to_string();
            turn.timing.mark(Mark::Recognized, now_ms());
            log.line(format!(
                "調べものの文（決めた言い方）: {}",
                log.said(reply)
            ));
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
        }
        return Flow::Next;
    }
    if let Some(ev) = ext_pick {
        (*turn, *pb) = own_start(
            cfg.live.as_mut(),
            lip,
            cut_now,
            out,
            cfg.expect_rate,
            now,
            log,
        );
        let say = ext_prepare(cfg, &ev, now, log);
        *digest_tail = say.tail;
        if say.finger {
            turn.hand = Hand::Finger;
        }
        *ext_now = Some(ev);
        match llm {
            Some(l) if l.submit_ext(&say.record, &say.fixed) => *phase = Phase::Thinking,
            _ => {
                *reply = say.fixed;
                if let Some(t) = digest_tail.take() {
                    reply.push_str(&t);
                }
                turn.timing.mark(Mark::Recognized, now_ms());
                log.line(format!(
                    "イベントの文（決めた言い方）: {}",
                    log.said(reply)
                ));
                if cfg.ext_voice_gather {
                    turn.gather = Some(crate::voice::Gather::new(
                        crate::voice::EXT_GATHER_MAX_MS,
                    ));
                }
                begin_voice(voice, reply, log, now, last_error);
                *phase = Phase::Speaking;
            }
        }
        return Flow::Next;
    }
    // r97: おやすみモード。話しかけの途中・割り込みの残り・調べものの待ちのときは頼まない
    let story_act = if ext_pick.is_none() {
        // r159: 台本の読み上げの間は、おやすみモードを始めない
        let busy = in_speech
            || draining_now
            || dg_asked.is_some()
            || dg_ready.is_some()
            || script_busy;
        story_want(cfg.live.as_mut(), busy, now)
    } else {
        None
    };
    if let Some(act) = story_act {
        (*turn, *pb) = own_start(
            cfg.live.as_mut(),
            lip,
            cut_now,
            out,
            cfg.expect_rate,
            now,
            log,
        );
        *story_now = true;
        story_style(voice, story_look);
        match story_start(act, cfg.live.as_mut(), llm, now, log) {
            Some(text) => {
                turn.timing.mark(Mark::Recognized, now);
                *reply = text;
                let say = story_say(story_look, reply);
                voice.arm_join(true);
                begin_voice(voice, &say, log, now, last_error);
                *phase = Phase::Speaking;
            }
            None => {
                *think_from = now_ms();
                *phase = Phase::Thinking;
            }
        }
        return Flow::Next;
    }
    // r101: 空いた時間（会話が 30 分なく、話しかけ・窓・お話・調べものの途中でない）に、台本の声を前もって作る
    if !in_speech
        && !wake_open
        && !draining_now
        && !story_busy
        && !script_busy
        && dg_asked.is_none()
        && dg_ready.is_none()
        && now >= last_talk_end + PREPARE_IDLE_MS
    {
        prepare_step(
            prep,
            cfg.live.as_ref().and_then(|l| l.story.as_ref()),
            voice,
            story_look,
            now,
            log,
        );
    }
    // r19: 聞き取りの窓が開いている（開ける予定の）間は知らせを話さない（用件を先に聞く）
    let pick = cfg
        .live
        .as_mut()
        .and_then(|l| l.inbox.as_mut())
        .and_then(|ic| inbox_sched.pick(ic, now, !held, last_talk_end, log));
    if let Some(pk) = pick {
        if let Some(m) = cfg.memory.as_mut() {
            let mut notes = Vec::new();
            m.count_event("notice", &mut notes);
            notes.into_iter().for_each(|n| log.line(n));
        }
        (*turn, *pb) = own_start(
            cfg.live.as_mut(),
            lip,
            cut_now,
            out,
            cfg.expect_rate,
            now,
            log,
        );
        *notice_digest = pk.digest;
        *notice = Some(pk.items);
        match llm {
            Some(l) if l.submit_notice(&pk.record, &pk.fixed) => {
                *phase = Phase::Thinking
            }
            _ => {
                *reply = pk.fixed;
                turn.timing.mark(Mark::Recognized, now_ms());
                log.line(format!("知らせの文（決めた言い方）: {}", log.said(reply)));
                begin_voice(voice, reply, log, now, last_error);
                *phase = Phase::Speaking;
            }
        }
        return Flow::Next;
    }
    // r117: 朝の一言が来なかった日の、夜のあいだのメールの知らせ（決めた言い方で、LLM は使わない）。
    // 無音が明けて待つ時間が過ぎたあと、後に回す理由（`night_mail_hold`）が無い最初の時に 1 回
    let nm_text = cfg
        .live
        .as_mut()
        .and_then(|l| night_mail_start(l, held, now, last_talk_end, log));
    if let Some((ev, n)) = nm_text {
        count_mail(cfg.memory.as_mut(), n, log);
        (*turn, *pb) = own_start(
            cfg.live.as_mut(),
            lip,
            cut_now,
            out,
            cfg.expect_rate,
            now,
            log,
        );
        turn.timing.mark(Mark::Recognized, now);
        turn.hand = Hand::Finger;
        *digest_tail = None;
        *reply = ev.fallback.clone();
        *ext_now = Some(ev);
        begin_voice(voice, reply, log, now, last_error);
        *phase = Phase::Speaking;
        return Flow::Next;
    }
    // r55: 決めた時刻のラジオの一言（1 日 1 回。決めた言い方で、LLM は使わない）
    let radio_text = cfg.live.as_mut().and_then(|l| {
        radio_start(
            l,
            in_speech || wake_open || story_busy || script_busy,
            now,
            last_talk_end,
            log,
        )
    });
    if let Some((s, digest_n)) = radio_text {
        if let Some(m) = cfg.memory.as_mut() {
            let mut notes = Vec::new();
            (0..digest_n).for_each(|_| m.count_event("grokbot", &mut notes));
            notes.into_iter().for_each(|n| log.line(n));
        }
        (*turn, *pb) = own_start(
            cfg.live.as_mut(),
            lip,
            cut_now,
            out,
            cfg.expect_rate,
            now,
            log,
        );
        *radio_now = true;
        turn.timing.mark(Mark::Recognized, now);
        fixed_look(turn, c, Emotion::Happy, None, now);
        *reply = s;
        begin_voice(voice, reply, log, now, last_error);
        *last_title = 0;
        *phase = Phase::Speaking;
        return Flow::Next;
    }
    // r155: 夜のふりかえり（1 日 1 回。予定・会話・件数を短くふりかえる）
    let evening_text = cfg.live.as_mut().and_then(|l| {
        evening_start(
            l,
            in_speech || wake_open || story_busy || script_busy || draining_now,
            now,
            last_talk_end,
            cfg.memory.as_ref(),
            cfg.morning_agenda.as_deref(),
            log,
        )
    });
    if let Some(recap) = evening_text {
        if let Some(m) = cfg.memory.as_mut() {
            let mut notes = Vec::new();
            m.count_event("evening", &mut notes);
            notes.into_iter().for_each(|n| log.line(n));
        }
        (*turn, *pb) = own_start(
            cfg.live.as_mut(),
            lip,
            cut_now,
            out,
            cfg.expect_rate,
            now,
            log,
        );
        *evening_now = true;
        turn.timing.mark(Mark::Recognized, now);
        fixed_look(turn, c, Emotion::Calm, None, now);
        *reply = recap.text;
        begin_voice(voice, reply, log, now, last_error);
        *last_title = 0;
        *phase = Phase::Speaking;
        return Flow::Next;
    }
    if cfg
        .live
        .as_ref()
        .and_then(|l| l.mic.as_ref())
        .is_some_and(|m| m.exhausted() && !m.in_speech())
    {
        log.line("流す WAV を流し終えた".into());
        *phase = Phase::Gap { until: now };
        return Flow::Next;
    }
    if listen_bc_play.as_ref().is_some_and(|p| p.finished()) {
        *listen_bc_play = None;
    }
    // r135: あいづちの音がまだ鳴っていれば（出口の遅れで長引いても）、鳴り終えて少しの間までマイクを数えない
    if listen_bc_play.is_some() {
        if let Some(m) = cfg.live.as_mut().and_then(|l| l.mic.as_mut()) {
            m.hold(BC_HOLD_TAIL_MS);
        }
    }
    // r77: 下見の聞き取りの結果（--early-end）。文は判定にだけ使い、記録には判定と字数だけを出す
    let mut ev: Vec<EndpointEvent> = Vec::new();
    if let (Some(r), Some(l)) = (rec, cfg.live.as_mut()) {
        if let (Some(hang_inc), Some(m)) = (l.early_end, l.mic.as_mut()) {
            while let Some(e) = r.try_event() {
                let RecEvent::Probe(seq, res, ms) = e else {
                    continue;
                };
                if seq == BC_SEQ {
                    // r79: 話している間の短い声の聞き取りが、話し終えたあとに届いた。使わない
                    drop(res);
                    if let Some(mut a) = bc_wait.take() {
                        a.wipe();
                    }
                    log.line(
                        "相づちかの聞き取りが話し終えたあとに届いたので使わない".into(),
                    );
                    continue;
                }
                let text = res.unwrap_or_default();
                // r135: 今の話しかけの下見に呼びかけがあれば、窓の外でもあいづちしてよい
                if bc_first_seq.is_some_and(|f| seq >= f) && l.wake.heard_wake(&text) {
                    *bc_wake = true;
                }
                let end = crate::turn_end::classify(&text);
                let chars = crate::wake::normalize(&text).chars().count();
                // r78: 先回りの返事。どちらでもない（いつも通り待つ）ときだけ、話し終えを待つ間に頼み始める
                if end == crate::turn_end::Ending::Unknown
                    && l.early_reply
                    && spec.is_none()
                    && barge_tail.is_none()
                    && l.drop_trivial.is_none()
                {
                    if let (Some(w), Some(lw)) = (
                        l.wake.peek(&text).filter(|t| !t.trim().is_empty()),
                        llm.filter(|w| !w.streams()),
                    ) {
                        let mb = ask_block(
                            cfg.context.as_ref(),
                            cfg.weather.as_ref(),
                            cfg.mailcal.as_ref(),
                            cfg.memory.as_mut(),
                            llm,
                            &w,
                            now_ms(),
                            log,
                        );
                        send_history(llm, conv_hist, hist_n > 0, now_ms());
                        conv_hist.sent(&w, mb.as_deref());
                        if lw.submit_with_memory(&w, mb) {
                            log.line(format!(
                                "先回り: 話し終えを待つ間に、下見の文で返事を頼み始めた（{} 字）",
                                w.chars().count()
                            ));
                            *spec = Some((w, now_ms()));
                        }
                    }
                }
                // r83: 調べる側が下見の文から自分で調べ始める（話し終えを待たない）。会話の中の文だけ（外に送るため）
                let wx_ready = crate::weather::is_weather(&text)
                    && cfg
                        .weather
                        .as_ref()
                        .is_some_and(|w| w.current(now_ms()).is_some());
                // r158: 作業の頼み（--task-ask）が取る文・聞き返しの答え・止める頼み・様子を聞く文は、調べものの下見に回さない（外に送らない）
                let ta_owns = cfg.task_ask.as_ref().is_some_and(|ta| {
                    ta.awaiting()
                        || crate::task_ask::intent(&text).is_some()
                        || crate::task_ask::cancel_intent(&text).is_some()
                        || crate::task_ask::status_intent(&text).is_some()
                });
                if dg_want.is_none() && !wx_ready && !ta_owns {
                    let peeked = l.wake.peek(&text);
                    if let Some((d, (q, auto))) = l
                        .delegate
                        .as_mut()
                        .and_then(|d| peeked.as_deref().and_then(|h| d.pick(h)).map(|p| (d, p)))
                    {
                        let id = d.start_as(&q, auto);
                        log.line(format!(
                            "調べもの（下見）: {}を、話し終えを待たずに調べ始めた",
                            log.said(&q)
                        ));
                        *dg_want = Some((id, q));
                        *dg_from_probe = true;
                    }
                }
                let what = match end {
                    crate::turn_end::Ending::Complete => match m.end_now(seq) {
                        Some(u) => {
                            ev.push(u);
                            "ここで話し終えにする".to_string()
                        }
                        None => "話し直したので使わない".to_string(),
                    },
                    crate::turn_end::Ending::Incomplete => {
                        if m.extend_hang(seq, hang_inc) {
                            format!("話し終えまで {hang_inc} ms 待つ")
                        } else {
                            "話し直したので使わない".to_string()
                        }
                    }
                    crate::turn_end::Ending::Unknown => {
                        format!("いつも通り {} ms 待つ", l.ep.hang_ms)
                    }
                };
                drop(text);
                log.line(format!(
                    "話し終えの下見: {}（{chars} 字、聞き取り {ms} ms）。{what}",
                    end.label()
                ));
            }
        }
    }
    ev.extend(
        cfg.live
            .as_mut()
            .and_then(|l| l.mic.as_mut())
            .map(|m| m.poll())
            .unwrap_or_default(),
    );
    for e in ev {
        match e {
            EndpointEvent::Pause {
                mut audio,
                seq,
                joined,
            } => {
                bc_first_seq.get_or_insert(seq);
                // r77: 話している途中の間。--early-end なら、そこまでを下見で聞き取る
                // r118: 長い話しかけの続きなら、前の区切りの文を頭につないだ文で下見する
                match (rec, cfg.live.as_ref().and_then(|l| l.early_end)) {
                    (Some(r), Some(_)) => {
                        r.submit_probe_joined(audio, seq, joined.map(|j| j.turn));
                    }
                    _ => audio.wipe(),
                }
            }
            EndpointEvent::Part { audio, turn, n } => {
                // r118: 長い話しかけ（--listen-long-ms）。区切りを先に聞き取りに渡し、マイクは止めずに続きを聞く
                log.line(format!(
                    "長い話しかけ: {n} 本目の区切り（{} ms）を聞き取りに渡し、続きを聞く",
                    audio.duration_ms()
                ));
                match rec {
                    Some(r) => {
                        r.submit_part(audio, turn);
                    }
                    None => {
                        let mut a = audio;
                        a.wipe();
                    }
                }
            }
            EndpointEvent::Started => {
                let (lvl_db, flr_db, v_db) = cfg
                    .live
                    .as_ref()
                    .and_then(|l| l.mic.as_ref())
                    .map(|m| (m.level_db(), m.floor_db(), m.voiced_db_so_far()))
                    .unwrap_or((0.0, 0.0, -100.0));
                log.line(format!("話し始め（強さ {lvl_db:.1} dB、床 {flr_db:.1} dB）"));
                // r18: 話している間に声の作り手を温めておく（冷えていると最初の区切りが遅い。README §1）
                // 直近の温め・発話から 120 秒以内はすでに温まっているため省き、呼びかけ待ち中の小さい生活音でも起こさない
                let engaged = cfg
                    .live
                    .as_ref()
                    .is_none_or(|l| !l.wake.on || l.wake.is_open());
                let start_db = if v_db > -99.0 { v_db } else { lvl_db };
                let last_voice_at =
                    super::warm::latest_voice_activity(*last_voice_warm, last_talk_end);
                if super::warm::should_warm_on_start(now, last_voice_at, engaged, start_db - flr_db)
                    && voice.warm()
                {
                    *last_voice_warm = Some(now);
                }
                *bc_first_seq = None;
                *bc_wake = false;
            }
            EndpointEvent::Breath { turn: bt, talk_ms } => {
                // r135: 長めに話している途中の息継ぎ。言ってよいときだけ、前もって作った小さめの声を 1 回鳴らし、
                // 鳴らす間はマイクの音を弱めて残し、声・黙りに数えない（話し終え・割り込みに取らない。1 つのターンのまま）
                if let Some(l) = cfg.live.as_mut() {
                    let heard = l.wake.hears_plain() || *bc_wake;
                    let free = listen_bc_play.is_none() && draining.is_none();
                    let ok = free && bc_hold(l, heard).is_none();
                    if let (Some(b), true) = (l.listen_bc.as_mut(), ok) {
                        if b.due(bt, talk_ms, now) {
                            if let Some((t, smp, rate)) = b.take(bt, now) {
                                let mut buf =
                                    desk_companion_proto::audio::AudioBuffer::new(
                                        rate, smp,
                                    );
                                let ms = buf.duration_ms();
                                match out.start(&buf, log) {
                                    Ok(pl) => {
                                        *listen_bc_play = Some(pl);
                                        if let Some(m) = l.mic.as_mut() {
                                            m.hold(ms + BC_HOLD_TAIL_MS);
                                        }
                                        ambient.nod();
                                        log.line(format!(
                                            "あいづち（r135）: {t}（話し始めから {:.1} 秒）",
                                            talk_ms as f64 / 1000.0
                                        ));
                                    }
                                    Err(e) => {
                                        b.total = b.total.saturating_sub(1);
                                        log.line(format!(
                                            "あいづち（r135）: 鳴らせない: {e}"
                                        ));
                                    }
                                }
                                buf.wipe();
                            }
                        }
                    }
                }
            }
            EndpointEvent::Dropped { voiced_ms } => {
                log.line(format!("短い音を捨てた（声の部分 {voiced_ms} ms）"))
            }
            EndpointEvent::Utterance {
                audio,
                voiced_ms,
                voiced_db,
                joined,
                cut,
            } => {
                *last_voice = Some((voiced_ms, voiced_db));
                // 割り込みは無し: ここから声を出し終えて gap_ms たつまで（Phase::Gap の終わり）マイクを止めたまま
                if let Some(m) = cfg.live.as_mut().and_then(|l| l.mic.as_mut()) {
                    m.set_muted(true);
                }
                *turn = Turn::default();
                lip.wipe();
                // 話し終えは、声が止んでから待った分（hang）だけ前。応答の時間は見つけた時から測る（待った分は記録に出す）
                turn.timing.mark(Mark::SpeechEnd, now);
                let db = if cfg
                    .live
                    .as_ref()
                    .is_some_and(|l| l.trivial_acoustic.is_some())
                {
                    format!("、声の強さ {voiced_db:.1} dBFS")
                } else {
                    String::new()
                };
                log.line(format!(
                    "話し終え（発話 {} ms、声の部分 {voiced_ms} ms{db}）。聞き取りに渡した{}",
                    audio.duration_ms(),
                    long_note(joined, cut, audio.duration_ms())
                ));
                match rec {
                    Some(r) => {
                        r.submit_joined(audio, joined.map(|j| j.turn));
                        *pb = open_out(out, cfg.expect_rate, log);
                        *phase = Phase::Recognizing;
                    }
                    None => {
                        let mut a = audio;
                        a.wipe();
                        *phase = Phase::Gap { until: now };
                    }
                }
                break;
            }
        }
    }
    Flow::Go
}
