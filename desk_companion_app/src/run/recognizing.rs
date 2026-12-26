//! 聞き取りを待っている間（`Phase::Recognizing`）の 1 回分。聞き取った文の直し・呼びかけの照合・決めた文で答える頼み
//! （読み上げの止め・おやすみモード・忘れて・時刻の差し替え・お薬・作業の頼み・音楽・タイマーなど）と、返事を頼む

use super::*;

/// 聞き取りの間に触る、`run` の持ち物
pub(super) struct Recog<'a> {
    pub cfg: &'a mut Config,
    pub voice: &'a mut dyn VoiceSource,
    pub log: &'a mut Logger,
    pub phase: &'a mut Phase,
    pub turn: &'a mut Turn,
    pub reply: &'a mut String,
    pub last_error: &'a mut Option<(String, u64)>,
    pub c: &'a mut Conductor,
    pub pb: &'a mut Option<StreamPlayback>,
    pub idx: &'a mut usize,
    pub ambient: &'a mut Ambient,
    pub stale_replies: &'a mut usize,
    pub last_voice: Option<(u64, f32)>,
    pub dg_want: &'a mut Option<(u64, String)>,
    pub dg_ready: &'a mut Option<crate::delegate::Found>,
    pub dg_from_probe: &'a mut bool,
    pub dg_asked: &'a mut Option<(crate::delegate::Found, u64)>,
    pub dg_tail: &'a mut Option<String>,
    pub conv_hist: &'a mut ConvHistory,
    pub held_frag: &'a mut Option<(String, u64)>,
    pub chat_ev: &'a mut Option<RecEvent>,
    pub spec: &'a mut Option<(String, u64)>,
    pub script_now: &'a mut bool,
    pub story_now: &'a mut bool,
    pub forget_ask: &'a mut Option<u64>,
    pub lip: &'a mut StreamLip,
    pub last_lip_rebuild: &'a mut u64,
    pub think_from: &'a mut u64,
    pub barge_tail: &'a mut Option<String>,
    pub rec: Option<&'a RecWorker>,
    pub llm: Option<&'a ReplyWorker>,
    pub t0: Instant,
    pub now: u64,
    pub hist_n: usize,
    pub story_look: &'a StoryLook,
    pub sleepy: &'a SleepyClock,
    pub last_dg: &'a Option<(String, String, u64)>,
}

pub(super) fn step(x: Recog<'_>) -> Flow {
    let Recog {
        cfg,
        voice,
        log,
        phase,
        turn,
        reply,
        last_error,
        c,
        pb,
        idx,
        ambient,
        stale_replies,
        last_voice,
        dg_want,
        dg_ready,
        dg_from_probe,
        dg_asked,
        dg_tail,
        conv_hist,
        held_frag,
        chat_ev,
        spec,
        script_now,
        story_now,
        forget_ask,
        lip,
        last_lip_rebuild,
        think_from,
        barge_tail,
        rec,
        llm,
        t0,
        now,
        hist_n,
        story_look,
        sleepy,
        last_dg,
    } = x;
    let now_ms = || t0.elapsed().as_millis() as u64;
    // r161: 聞き取った文の直し（--asr-fix のときだけ。無ければ聞き取りの結果をそのまま受ける）
    let fix_ok = *idx >= cfg.inputs.len()
        && !cfg.script_read.as_ref().is_some_and(|s| s.active())
        && chat_ev.is_none();
    let gate = cfg.live.as_ref().map(|l| &l.wake);
    let (ev, fix_note) = crate::asr_fix::step(
        cfg.asr_fix.as_mut(),
        || chat_ev.take().or_else(|| rec.and_then(|r| r.try_event())),
        |t| fix_ok && gate.is_some_and(|g| g.peek(t).is_some()),
        gate.map(|g| &g.cfg),
        now,
    );
    if let Some(n) = fix_note {
        log.line(n);
    }
    if let Some(RecEvent::Heard(res, ms)) = ev {
        // r78: 先回りで頼んだ返事は、下で同じ文と分かったときだけ使う。それ以外の道（捨てる・呼びかけだけ・
        // 短すぎる・忘れて など）では、届いたら捨てる
        *dg_tail = None;
        let spec_now = spec.take();
        if spec_now.is_some() {
            *stale_replies += 1;
        }
        // r83: 下見で始めた調べものは、下で同じ頼みと分かったときだけ使う（ほかの道では、届いたら捨てる）
        let dg_probe = if std::mem::take(dg_from_probe) {
            dg_want.take()
        } else {
            None
        };
        turn.timing.mark(Mark::Heard, now);
        turn.rec_ms = Some(ms);
        turn.heard = res.as_ref().ok().cloned();
        // r19: 呼びかけの照合。捨てる文は中身を記録せず、どこにも渡さない
        let mut wake_only = false;
        let mut joined_from: Option<String> = None;
        let live_turn = *idx >= cfg.inputs.len();
        // r159: 読み上げの間は、呼びかけ無しの「止めて」「ちょっと待って」「続けて」を先に見る（文は記録しない）
        let script_hit =
            match (live_turn, cfg.script_read.as_mut(), turn.heard.as_deref()) {
                (true, Some(sr), Some(t)) => sr.heard(t, now),
                _ => None,
            };
        if let Some((say, note)) = script_hit {
            log.line(format!("{note}（聞き取り {ms} ms）"));
            script_say(turn, script_now, reply, say, now);
            let _ = c.command(Command::SetExpression(turn.feeling.expression()), now);
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        if let (true, Some(l)) = (live_turn, cfg.live.as_mut()) {
            if let Some(text) = turn.heard.take() {
                let was_open = l.wake.hears_plain();
                let d = l.wake.judge(&text);
                use desk_companion_haas::RetryNote;
                let first = rec.and_then(|r| r.take_retry_note());
                let retried = matches!(first, Some(RetryNote::Used { .. }));
                if l.wake.on {
                    let shown = match (l.wake.cfg.log_text, first) {
                        (true, Some(RetryNote::Used { first: f })) => {
                            format!("、文「{text}」（聞き直し。最初は「{f}」）")
                        }
                        // 2026-11-11: 使わなかった聞き直しも書く（「ルナ」の取りこぼしを調べる用）
                        (true, Some(RetryNote::Unused { retried })) => {
                            format!("、文「{text}」（聞き直しは「{retried}」で使わず）")
                        }
                        (true, None) => format!("、文「{text}」"),
                        (false, Some(RetryNote::Used { .. })) => "（聞き直し）".into(),
                        (false, _) => String::new(),
                    };
                    log.line(format!(
                        "{}（聞き取り {ms} ms）{shown}",
                        crate::wake::log_line(&d, &l.wake.cfg)
                    ));
                }
                match d {
                    crate::wake::Decision::Answer { text: t, how } => {
                        // r99: 持っておいた切れ端があれば頭につなぐ
                        let t = match held_frag.take() {
                            Some((h, at)) if now <= at + crate::fragment::HOLD_MS => {
                                log.line(format!(
                                    "切れ端（{} 字）を、{} ms あとに来た話の頭につないだ",
                                    h.chars().count(),
                                    now - at
                                ));
                                let j = crate::fragment::join(&h, &t);
                                joined_from = Some(h);
                                j
                            }
                            _ => t,
                        };
                        if l.hold_fragments
                            && (how == crate::wake::HOW_WINDOW_PLAIN || how == crate::wake::HOW_CALL_PLAIN)
                            && crate::fragment::is_fragment(&t)
                        {
                            let shown = if l.wake.cfg.log_text {
                                format!("、文「{t}」")
                            } else {
                                String::new()
                            };
                            log.line(format!(
                                "切れ端（{} 字）なので返事をせず、窓を開けたまま次の話を待つ{shown}",
                                crate::wake::normalize(&t).chars().count()
                            ));
                            *held_frag = Some((t, now));
                            l.wake.button(now, false);
                            *pb = None;
                            *phase = Phase::Gap { until: now };
                            return Flow::Next;
                        }
                        turn.heard = Some(t)
                    }
                    crate::wake::Decision::WakeOnly if l.wake.quiet_wake(retried, was_open) => {
                        log.line(format!(
                            "聞き直しで拾った呼びかけだけなので、声は返さずに {} 秒の窓を黙って開ける",
                            l.wake.cfg.window_ms as f64 / 1000.0
                        ));
                        *pb = None;
                        *phase = Phase::Gap { until: now };
                        return Flow::Next;
                    }
                    crate::wake::Decision::WakeOnly => {
                        wake_only = true;
                        turn.heard = Some(String::new());
                    }
                    crate::wake::Decision::Discard { .. } => {
                        drop(text);
                        *pb = None;
                        *phase = Phase::Gap { until: now };
                        return Flow::Next;
                    }
                }
            }
        }
        if !wake_only {
            log.line(format!(
                "聞き取り: {}（{ms} ms）{}",
                log.said(&turn.heard.clone().unwrap_or_default()),
                res.err()
                    .map(|e| format!(" 誤り: {e:?}"))
                    .unwrap_or_default()
            ));
        }
        // r97: おやすみモードで題材を聞いていたら、聞こえた文を題材にする。語っている途中なら、やめて普通に答える
        if let (Some(t), Some(st)) = (
            turn.heard.clone(),
            cfg.live.as_mut().and_then(|l| l.story.as_mut()),
        ) {
            if let Some((note, act)) = st.heard(&t, now) {
                log.line(note);
                if let Some(crate::story::Act::Say { text, .. }) = act {
                    *story_now = true;
                    story_style(voice, story_look);
                    turn.timing.mark(Mark::Recognized, now);
                    *reply = text;
                    let say = story_say(story_look, reply);
                    voice.arm_join(true);
                    begin_voice(voice, &say, log, now, last_error);
                    *phase = Phase::Speaking;
                } else {
                    *pb = None;
                    *phase = Phase::Gap { until: now };
                }
                return Flow::Next;
            }
            if st.active() && !wake_only {
                log.line(st.stop("話しかけられた"));
            }
        }
        // r59: 声の「今のは忘れて」（--memory-forget-voice のときだけ）。LLM には渡さず、決めた文で答える
        let forget = match (wake_only, turn.heard.clone()) {
            (false, Some(t)) => {
                forget_step(cfg.memory.as_mut(), forget_ask, &t, now, log)
            }
            _ => None,
        };
        if let Some((text, asked)) = forget {
            // r101: 記憶から消したやり取りは、前のやり取りからも落とす
            if text == crate::memory::voice::FORGOT {
                conv_hist.forget_last();
            }
            turn.timing.mark(Mark::Recognized, now);
            *reply = text.to_string();
            log.line(format!(
                "返答の文（忘れての決めた文）: {}",
                log.said(reply)
            ));
            // 聞き返したら、答えを呼びかけなしで聞けるように話し終えたら窓を開ける
            if let (true, true, Some(l)) = (asked, live_turn, cfg.live.as_mut()) {
                l.wake.button(now, false);
            }
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        let diary = match (wake_only, turn.heard.as_deref()) {
            (false, Some(t)) => diary_step(cfg.memory.as_ref(), t, log),
            _ => None,
        };
        if let Some(text) = diary {
            turn.timing.mark(Mark::Recognized, now);
            ambient.nod();
            *reply = text;
            log.line(format!("返答の文（日記の読み上げ）: {}", log.said(reply)));
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        // 声の「それメモしといて」（--memory-notes があるときだけ。直前の調べものや会話を Markdown で保存）
        let saved = match (wake_only, turn.heard.as_deref()) {
            (false, Some(t)) => {
                save_note_step(cfg.memory.as_mut(), last_dg.as_ref(), conv_hist, t, now, log)
            }
            _ => None,
        };
        if let Some(text) = saved {
            turn.timing.mark(Mark::Recognized, now);
            ambient.nod();
            *reply = text;
            log.line(format!("返答の文（メモ保存の決めた文）: {}", log.said(reply)));
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        // 時刻の差し替え（「明日のお薬を21時にして」）。お薬の答えより先に見る（「薬」の言葉が重なるため）
        let sched = if wake_only {
            None
        } else {
            sched_voice(cfg.live.as_mut(), turn.heard.as_deref(), log)
        };
        if let Some(text) = sched {
            turn.timing.mark(Mark::Recognized, now);
            ambient.nod();
            *reply = text;
            log.line(format!("返答の文（時刻の差し替えの決めた文）: {}", log.said(reply)));
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        // 毒の強さ（--tone のときだけ）。「毒多めでいいよ」「もうちょっと優しくして」。決めた文で答える（記憶の会話には入れない）
        let tone = match (wake_only, turn.heard.as_deref(), cfg.live.as_mut().and_then(|l| l.tone.as_mut())) {
            (false, Some(h), Some(t)) => t.voice(h),
            _ => None,
        };
        if let Some((text, note)) = tone {
            turn.timing.mark(Mark::Recognized, now);
            ambient.nod();
            log.line(note);
            *reply = text;
            log.line(format!("返答の文（毒の強さの決めた文）: {}", log.said(reply)));
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        // 夜のお薬の答え・「薬飲んだっけ？」（--medicine のときだけ）。決めた文で答える（記憶の会話には入れない）
        let med = if wake_only {
            None
        } else {
            med_voice(cfg.live.as_mut(), turn.heard.as_deref(), log)
        };
        if let Some((i, text)) = med {
            turn.timing.mark(Mark::Recognized, now);
            turn.felt = true;
            turn.feeling = mood::with_sleepy_hours(
                if i == crate::medicine::Intent::Took {
                    Emotion::Happy
                } else {
                    Emotion::Calm
                },
                sleepy.now(),
            );
            let _ = c.command(Command::SetExpression(turn.feeling.expression()), now);
            ambient.nod();
            *reply = text;
            log.line(format!("返答の文（お薬の決めた文）: {}", log.said(reply)));
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        // r158: Claude / Gemini への作業の頼み（--task-ask のときだけ）。聞き返しの答えもここで取る。
        // 名前と頼みの言い方がそろった文だけなので、タイマー・ポモドーロ・調べものより先に見る（記憶の会話には入れない）
        let ta = match (wake_only, turn.heard.as_deref()) {
            (false, Some(t)) => task_ask_step(cfg.task_ask.as_mut(), t, now, log),
            _ => None,
        };
        if let Some((text, asked)) = ta {
            turn.timing.mark(Mark::Recognized, now);
            *reply = text;
            // 聞き返しは頼みの文を含むので、--log-text でも字数だけ
            log.line(format!(
                "返答の文（作業の頼みの決めた文）: {} 字",
                reply.chars().count()
            ));
            // 聞き返したら、答えを呼びかけなしで聞けるように話し終えたら窓を開ける
            if let (true, true, Some(l)) = (asked, live_turn, cfg.live.as_mut()) {
                l.wake.button(now, false);
            }
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        let quick = if wake_only {
            None
        } else {
            quick_voice(cfg.live.as_mut(), turn.heard.as_deref(), sleepy, log)
        };
        if let Some(q) = quick {
            turn.timing.mark(Mark::Recognized, now);
            fixed_look(turn, c, q.feeling, q.hand, now);
            ambient.nod();
            *reply = q.text;
            log.line(format!(
                "返答の文（{}の決めた文）: {}",
                q.what,
                log.said(reply)
            ));
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        // r45: 短すぎる聞き取りは返事をせずに待ちに戻る（opt-in。中身は --log-text のときだけ上の行に出る）
        if let (true, false, Some(mode), Some(t)) = (
            live_turn && !crate::discord_audio::chat_turn(),
            wake_only,
            cfg.live.as_ref().and_then(|l| l.drop_trivial),
            turn.heard.as_deref(),
        ) {
            let ac = cfg.live.as_ref().and_then(|l| l.trivial_acoustic);
            let v = crate::trivial::judge(t, mode, ac, last_voice);
            if v == crate::trivial::Verdict::KeepByVoice {
                if let (Some(a), Some((ms, db))) = (ac, last_voice) {
                    log.line(format!(
                        "短い聞き取りだが声は普通（声の部分 {ms} ms、{db:.1} dBFS。しきい値 {} ms・{:.1} dBFS）なので返事をする",
                        a.short_ms, a.quiet_db
                    ));
                }
            }
            if v == crate::trivial::Verdict::Drop {
                let why = match (ac, last_voice) {
                    (Some(_), Some((ms, db))) => {
                        format!("、声の部分 {ms} ms、{db:.1} dBFS")
                    }
                    _ => String::new(),
                };
                log.line(format!(
                    "短すぎる聞き取り（{} 字、{}{why}）なので返事をせずに待ちに戻る",
                    t.chars().count(),
                    mode.name()
                ));
                turn.heard = None;
                *pb = None;
                *phase = Phase::Gap { until: now };
                return Flow::Next;
            }
        }
        // 呼びかけ待ち中（窓が閉じている間）の聞き取れない物音は、困った顔や 1.2 秒待ちにせず静かに待ちに戻る
        let passive_unheard = turn.heard.is_none()
            && should_quietly_ignore_unheard(
                live_turn,
                cfg.live.as_ref().is_some_and(|l| l.wake.on),
                cfg.live.as_ref().is_some_and(|l| l.wake.hears_plain()),
            );
        if passive_unheard {
            log.line("呼びかけ待ち中の聞き取れない音なので、表情を変えずに待ちに戻る".into());
            *pb = None;
            *phase = Phase::Gap { until: now };
            return Flow::Next;
        }
        // r17: 聞き取れたら穏やかなまま（返事が決まったら感情を決める）。聞き取れなければ困った
        if turn.heard.is_none() {
            turn.feeling = Emotion::Troubled;
            let _ = c.command(Command::SetExpression(Expression::Troubled), now);
        }
        // r17: マイクの発話で聞き取れなかったとき（物音など）は返事をせずに待ちに戻る（困った顔を少し見せる）
        if turn.heard.is_none() && *idx >= cfg.inputs.len() {
            log.line("聞き取れなかったので返事をせずに待ちに戻る".into());
            *pb = None;
            *phase = Phase::Gap { until: now + 1_200 };
            *idx += 1;
            return Flow::Next;
        }
        if wake_only {
            // 呼びかけだけ: LLM に聞かず決まった返事。話し終えて聞き始めたら窓を開ける（WakeGate が覚えている）
            turn.timing.mark(Mark::Recognized, now);
            *reply = cfg
                .live
                .as_mut()
                .map(|l| l.wake.next_reply_now())
                .unwrap_or_default();
            log.line(format!(
                "返答の文（呼びかけへの返事）: {}",
                log.said(reply)
            ));
            begin_voice(voice, reply, log, now, last_error);
            *phase = Phase::Speaking;
            return Flow::Next;
        }
        let doubt = match (
            live_turn && !crate::discord_audio::chat_turn(),
            turn.heard.as_deref(),
            cfg.live.as_mut().and_then(|l| l.heard_doubt.as_mut()),
        ) {
            (true, Some(t), Some(h)) if !crate::weather::is_weather(t) => {
                h.act(t, last_voice, joined_from.as_deref(), now)
            }
            _ => None,
        };
        let mut doubt_hint = None;
        match doubt {
            Some((d, crate::heard_doubt::Act::Ask(line))) => {
                log.line(format!(
                    "聞き取りの疑い（{}、{} 字）なので、決めた文で一言聞き返して窓を開ける",
                    d.name(),
                    turn.heard.as_deref().unwrap_or("").chars().count()
                ));
                turn.timing.mark(Mark::Recognized, now);
                *reply = line.to_string();
                log.line(format!("返答の文（聞き返しの決めた文）: {}", log.said(reply)));
                if let Some(l) = cfg.live.as_mut() {
                    l.wake.button(now, false);
                }
                begin_voice(voice, reply, log, now, last_error);
                *phase = Phase::Speaking;
                return Flow::Next;
            }
            Some((d, crate::heard_doubt::Act::Hint(h))) => {
                log.line(format!(
                    "聞き取りの疑い（{}、{} 字）なので、深読みしないよう返事の頼みに注を添える",
                    d.name(),
                    turn.heard.as_deref().unwrap_or("").chars().count()
                ));
                doubt_hint = Some(h);
            }
            None => {}
        }
        // r81: 調べものの頼み。その場は決まった返事をして、裏で調べる（結果は待っている間に話す）
        // r85: 天気の頼みは、予報を持っていれば調べものに回さず、予報を添えてそのまま答える
        let wx_ready = turn
            .heard
            .as_deref()
            .is_some_and(crate::weather::is_weather)
            && cfg
                .weather
                .as_ref()
                .is_some_and(|w| w.current(now_ms()).is_some());
        if live_turn && !wx_ready {
            let heard = turn.heard.clone();
            if let Some((d, (q, auto))) = cfg
                .live
                .as_mut()
                .and_then(|l| l.delegate.as_mut())
                .and_then(|d| heard.as_deref().and_then(|h| d.pick(h)).map(|p| (d, p)))
            {
                let reused = dg_probe.as_ref().is_some_and(|(_, pq)| *pq == q);
                if reused {
                    *dg_want = dg_probe.clone();
                } else {
                    *dg_want = Some((d.start_as(&q, auto), q.clone()));
                }
                turn.timing.mark(Mark::Recognized, now);
                *reply = crate::delegate::ACK.to_string();
                log.line(format!(
                    "調べもの{}: {}{}",
                    if auto { "（自動）" } else { "" },
                    log.said(&q),
                    if reused {
                        "は下見で調べ始めていたので、それを使う。結果は待っている間に話す"
                    } else {
                        "を裏で調べ始めた。結果は待っている間に話す"
                    }
                ));
                begin_voice(voice, reply, log, now, last_error);
                *phase = Phase::Speaking;
                return Flow::Next;
            }
        }
        // r83: 調べもののまとめを頼んである間に相手が話した。まとめの返事は届いたら捨て、結果は残して後で頼み直す
        if llm.is_some() {
            if let Some((f, _)) = dg_asked.take() {
                *stale_replies += 1;
                log.line("調べもの: 話しかけが先に来たので、頼んであったまとめは捨てて後で頼み直す".into());
                *dg_ready = Some(f);
            }
        }
        // r78: 先回りで頼んだ文と同じなら、その返事を使う（頼み直さない）
        let reuse = match &spec_now {
            Some(_) if doubt_hint.is_some() => {
                log.line("先回り: 聞き取りの注を添えるので、先に頼んだ返事は届いたら捨てる".into());
                None
            }
            Some((t, at)) if Some(t.as_str()) == turn.heard.as_deref() => {
                *stale_replies -= 1;
                log.line(format!(
                    "先回り: 話し終えの聞き取りが同じ文なので、{} ms 前に頼んだ返事を使う",
                    now_ms().saturating_sub(*at)
                ));
                Some(*at)
            }
            Some(_) => {
                log.line(
                    "先回り: 話し終えの聞き取りが下見と違うので、先に頼んだ返事は届いたら捨てる"
                        .into(),
                );
                None
            }
            None => None,
        };
        let submitted = match reuse {
            Some(_) => true,
            None => {
                let mut mb = ask_block(
                    cfg.context.as_ref(),
                    cfg.weather.as_ref(),
                    cfg.mailcal.as_ref(),
                    cfg.memory.as_mut(),
                    llm,
                    turn.heard.as_deref().unwrap_or(""),
                    now_ms(),
                    log,
                );
                // r54: 割り込みの直後の 1 回だけ、どこまで話したか（自分の返事の最後の数文字）を頭に添える
                if let (Some(t), true) = (barge_tail.take(), llm.is_some()) {
                    if let Some(h) = crate::barge::hint(&t) {
                        log.line(format!(
                            "割り込み: どこまで話したかを添えた{}",
                            log.said(&t)
                        ));
                        mb = Some(format!("{h}{}", mb.unwrap_or_default()));
                    }
                }
                if let Some(h) = doubt_hint.take() {
                    mb = Some(format!("{h}{}", mb.unwrap_or_default()));
                }
                let k = send_history(llm, conv_hist, hist_n > 0, now_ms());
                if k > 0 {
                    log.line(format!("前のやり取りを {k} 組添えた"));
                }
                conv_hist.sent(turn.heard.as_deref().unwrap_or(""), mb.as_deref());
                llm.is_some_and(|l| {
                    l.submit_with_memory(turn.heard.as_deref().unwrap_or(""), mb)
                })
            }
        };
        match llm {
            Some(_) if submitted => {
                *think_from = reuse.unwrap_or_else(now_ms);
                // r77: 問いかけなら、つなぎの言葉をすぐ入れる（--filler。マイクの回だけ）
                if live_turn
                    && turn
                        .heard
                        .as_deref()
                        .is_some_and(crate::turn_end::is_question)
                {
                    play_filler(
                        cfg.live.as_mut().and_then(|l| l.fillers.as_mut()),
                        true,
                        cfg.expect_rate,
                        pb,
                        lip,
                        c,
                        turn,
                        last_lip_rebuild,
                        now,
                        log,
                    );
                }
                *phase = Phase::Thinking
            }
            _ => {
                turn.timing.mark(Mark::Recognized, now);
                *reply = fixed_reply(turn.heard.as_deref().unwrap_or("")).to_string();
                log.line(format!("返答の文（仮の固定文）: {}", log.said(reply)));
                begin_voice(voice, reply, log, now, last_error);
                *phase = Phase::Speaking;
            }
        }
    }
    Flow::Go
}

/// 呼びかけ待ち中（窓が閉じている間）のマイク入力で聞き取れなかった音（生活音など）か。
/// こうした音は困った顔や 1.2 秒待ち・30 FPS 化を起こさず、静かに待ちに戻す。
fn should_quietly_ignore_unheard(live_turn: bool, wake_on: bool, hears_plain: bool) -> bool {
    live_turn && wake_on && !hears_plain
}

#[cfg(test)]
mod passive_unheard_tests {
    use super::should_quietly_ignore_unheard;

    #[test]
    fn ignores_unheard_only_for_live_passive_wake_waiting() {
        assert!(should_quietly_ignore_unheard(true, true, false));
        assert!(!should_quietly_ignore_unheard(true, true, true));
        assert!(!should_quietly_ignore_unheard(true, false, false));
        assert!(!should_quietly_ignore_unheard(false, true, false));
    }
}
