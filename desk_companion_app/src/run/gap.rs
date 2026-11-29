//! 間（`Phase::Gap`）が明けたときの 1 回分。終わり・マイクで待つ・次の入力（文・聞き取った文）を渡す

use super::*;

/// 間が明けたときに触る、`run` の持ち物
pub(super) struct GapStep<'a> {
    pub cfg: &'a mut Config,
    pub voice: &'a mut dyn VoiceSource,
    pub llm: Option<&'a ReplyWorker>,
    pub log: &'a mut Logger,
    pub t0: Instant,
    pub now: u64,
    /// 終わった回の数（`results` の長さ）
    pub turns_done: usize,
    pub phase: &'a mut Phase,
    pub idx: &'a mut usize,
    pub barge_tail: &'a mut Option<String>,
    pub c: &'a mut Conductor,
    pub duck: &'a mut Option<u64>,
    pub bc_wait: &'a mut Option<desk_companion_proto::audio::AudioBuffer>,
    pub waits: &'a mut usize,
    pub turn: &'a mut Turn,
    pub lip: &'a mut StreamLip,
    pub out: &'a mut OutSlot,
    pub pb: &'a mut Option<StreamPlayback>,
    pub reply: &'a mut String,
    pub script_now: &'a mut bool,
    pub forget_ask: &'a mut Option<u64>,
    pub conv_hist: &'a mut ConvHistory,
    pub think_from: &'a mut u64,
    pub last_error: &'a mut Option<(String, u64)>,
}

pub(super) fn step(x: GapStep<'_>) -> Flow {
    let GapStep {
        cfg,
        voice,
        llm,
        log,
        t0,
        now,
        turns_done,
        phase,
        idx,
        barge_tail,
        c,
        duck,
        bc_wait,
        waits,
        turn,
        lip,
        out,
        pb,
        reply,
        script_now,
        forget_ask,
        conv_hist,
        think_from,
        last_error,
    } = x;
    let now_ms = || t0.elapsed().as_millis() as u64;
    let live_done = cfg
        .live
        .as_ref()
        .map(|l| {
            l.max_turns.is_some_and(|n| turns_done >= n)
                || l.mic.as_ref().is_some_and(|m| m.exhausted())
        })
        .unwrap_or(true);
    if *idx >= cfg.inputs.len() && live_done {
        *phase = Phase::Done;
    } else if *idx >= cfg.inputs.len() {
        *barge_tail = None;
        if let Some(m) = cfg.live.as_mut().and_then(|l| l.mic.as_mut()) {
            m.set_muted(false);
        }
        let _ = c.command(Command::SetExpression(Expression::Neutral), now);
        log.line(format!("--- {} 回目（マイクで待っている）---", *idx + 1));
        // r79: 話している間の聞き分けの状態は持ち越さない
        *duck = None;
        if let Some(mut a) = bc_wait.take() {
            a.wipe();
        }
        *phase = Phase::Waiting;
        *waits += 1;
        if let Some(l) = cfg.live.as_mut() {
            if l.sim_button.contains(waits) {
                l.wake.button(now, true);
                log.line(format!(
                    "ボタン（確かめ用に押したことにした）: 次の 1 回は呼びかけなしで聞く（{} 秒）",
                    l.wake.cfg.window_ms as f64 / 1000.0
                ));
            } else if let Some(ms) = l.wake.on_listen(now) {
                log.line(format!(
                    "聞き取りの窓を開けた（{} 秒。呼びかけなしで聞く）",
                    ms as f64 / 1000.0
                ));
            }
        }
    } else {
        *turn = Turn::default();
        lip.wipe();
        let _ = c.command(Command::SetExpression(Expression::Neutral), now);
        match &cfg.inputs[*idx] {
            Input::Text(t) => {
                log.line(format!("--- {} 回目（文をそのまま渡す）---", *idx + 1));
                turn.timing.mark(Mark::SpeechEnd, now);
                *pb = open_out(out, cfg.expect_rate, log);
                turn.timing.mark(Mark::Recognized, now_ms());
                *reply = t.clone();
                begin_voice(voice, reply, log, now, last_error);
                *phase = Phase::Speaking;
            }
            Input::Heard(t) => {
                log.line(format!(
                    "--- {} 回目（聞き取った文として渡す: {}）---",
                    *idx + 1,
                    log.said(t)
                ));
                turn.timing.mark(Mark::SpeechEnd, now);
                turn.timing.mark(Mark::Heard, now);
                *pb = open_out(out, cfg.expect_rate, log);
                turn.heard = Some(t.clone());
                // r159: 読み上げの間の「止めて」など（マイクの回と同じ決まり）
                if let Some((say, note)) =
                    cfg.script_read.as_mut().and_then(|s| s.heard(t, now))
                {
                    log.line(note);
                    script_say(turn, script_now, reply, say, now);
                    begin_voice(voice, reply, log, now, last_error);
                    *phase = Phase::Speaking;
                    return Flow::Next;
                }
                // r59: 声の「今のは忘れて」（chat の確かめ用。マイクの回と同じ決まり）
                if let Some((text, _)) =
                    forget_step(cfg.memory.as_mut(), forget_ask, t, now, log)
                {
                    if text == crate::memory::voice::FORGOT {
                        conv_hist.forget_last();
                    }
                    *reply = text.to_string();
                    turn.timing.mark(Mark::Recognized, now_ms());
                    log.line(format!(
                        "返答の文（忘れての決めた文）: {}",
                        log.said(reply)
                    ));
                    begin_voice(voice, reply, log, now, last_error);
                    *phase = Phase::Speaking;
                    return Flow::Next;
                }
                if let Some(text) = diary_step(cfg.memory.as_ref(), t, log) {
                    *reply = text;
                    turn.timing.mark(Mark::Recognized, now_ms());
                    log.line(format!("返答の文（日記の読み上げ）: {}", log.said(reply)));
                    begin_voice(voice, reply, log, now, last_error);
                    *phase = Phase::Speaking;
                    return Flow::Next;
                }
                // r158: Claude / Gemini への作業の頼み（chat の確かめ用。マイクの回と同じ決まり。--task-ask のときだけ）
                if let Some((text, _)) =
                    task_ask_step(cfg.task_ask.as_mut(), t, now, log)
                {
                    *reply = text;
                    turn.timing.mark(Mark::Recognized, now_ms());
                    // 聞き返しは頼みの文を含むので、--log-text でも字数だけ
                    log.line(format!(
                        "返答の文（作業の頼みの決めた文）: {} 字",
                        reply.chars().count()
                    ));
                    begin_voice(voice, reply, log, now, last_error);
                    *phase = Phase::Speaking;
                    return Flow::Next;
                }
                let mb = ask_block(
                    cfg.context.as_ref(),
                    cfg.weather.as_ref(),
                    cfg.mailcal.as_ref(),
                    cfg.memory.as_mut(),
                    llm,
                    t,
                    now_ms(),
                    log,
                );
                match llm {
                    Some(l) if l.submit_with_memory(t, mb) => {
                        *think_from = now_ms();
                        *phase = Phase::Thinking
                    }
                    _ => {
                        *reply = fixed_reply(t).to_string();
                        turn.timing.mark(Mark::Recognized, now_ms());
                        log.line(format!("返答の文（固定）: {}", log.said(reply)));
                        begin_voice(voice, reply, log, now, last_error);
                        *phase = Phase::Speaking;
                    }
                }
            }
        }
    }
    Flow::Go
}
