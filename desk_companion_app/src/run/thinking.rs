//! 返事を考えている間（`Phase::Thinking`）の 1 回分。つなぎの言葉・先に作り始める区切り・届いた返事の受け取り

use super::*;

/// 考えている間に触る、`run` の持ち物
pub(super) struct Think<'a> {
    pub cfg: &'a mut Config,
    pub voice: &'a mut dyn VoiceSource,
    pub llm: Option<&'a ReplyWorker>,
    pub log: &'a mut Logger,
    pub t0: Instant,
    pub now: u64,
    pub think_from: u64,
    pub hist_n: usize,
    pub story_look: &'a StoryLook,
    pub phase: &'a mut Phase,
    pub turn: &'a mut Turn,
    pub notice: &'a mut Option<Vec<(String, String)>>,
    pub ext_now: &'a mut Option<crate::ext::ExtEvent>,
    pub digest_tail: &'a mut Option<String>,
    pub dg_tail: &'a mut Option<String>,
    pub story_now: &'a mut bool,
    pub cut_now: &'a mut bool,
    pub stale_replies: &'a mut usize,
    pub conv_hist: &'a mut ConvHistory,
    pub c: &'a mut Conductor,
    pub idx: &'a mut usize,
    pub pb: &'a mut Option<StreamPlayback>,
    pub lip: &'a mut StreamLip,
    pub last_lip_rebuild: &'a mut u64,
    pub reply: &'a mut String,
    pub last_error: &'a mut Option<(String, u64)>,
    pub last_talk_end: &'a mut u64,
}

pub(super) fn step(x: Think<'_>) -> Flow {
    let Think {
        cfg,
        voice,
        llm,
        log,
        t0,
        now,
        think_from,
        hist_n,
        story_look,
        phase,
        turn,
        notice,
        ext_now,
        digest_tail,
        dg_tail,
        story_now,
        cut_now,
        stale_replies,
        conv_hist,
        c,
        idx,
        pb,
        lip,
        last_lip_rebuild,
        reply,
        last_error,
        last_talk_end,
    } = x;
    let now_ms = || t0.elapsed().as_millis() as u64;
    // r77: 聞き取りから delay_ms たっても返事が来ないなら、つなぎの言葉を入れる（--filler。返事の回だけ）
    let delay = cfg
        .live
        .as_ref()
        .and_then(|l| l.fillers.as_ref())
        .map(|f| f.delay_ms);
    if let (Some(d), Some(h)) = (delay, turn.timing.get(Mark::Heard)) {
        if !turn.filler
            && turn.early.is_none()
            && notice.is_none()
            && ext_now.is_none()
            && !*story_now
            && !*cut_now
            && *idx >= cfg.inputs.len()
            && now >= h + d
        {
            play_filler(
                cfg.live.as_mut().and_then(|l| l.fillers.as_mut()),
                false,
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
    }
    if turn.early.is_none() && notice.is_none() && !*cut_now {
        if let Some(e) = llm.and_then(|l| l.try_early()) {
            let at = now_ms().saturating_sub(think_from);
            log.line(format!(
                "流れ: 最初の区切りが揃ったので先に作り始める（{} 字、考え始めから {at} ms）",
                e.chars().count()
            ));
            if let Err(er) = voice.begin(&e) {
                log.line(format!("声を作れない: {er}"));
            }
            turn.early = Some((e, at));
        }
    }
    if let Some(r) = llm.and_then(|l| l.try_reply()) {
        let now = now_ms();
        if *stale_replies > 0 {
            // r78: 先回りで頼んで使わなかった返事。話さずに捨てて、次の返事を待つ
            *stale_replies -= 1;
            drop(r);
            log.line("先回り: 使わなかった返事が届いたので捨てた".into());
            return Flow::Next;
        }
        if *cut_now {
            // r20: 考えている間に黙らせた。返事は話さずに捨てる
            *cut_now = false;
            drop(r);
            log.line(format!(
                "黙らせたので、考えた{}を話さずに捨てた",
                if notice.is_some() {
                    "知らせ"
                } else {
                    "返事"
                }
            ));
            story_stop(story_now, voice, cfg.live.as_mut(), "黙らせた", log);
            if notice.take().is_some() | ext_now.take().is_some() {
                log.line(
                    "知らせは読んだ印を付けずに残した（黙らせるのが終わったら話す）"
                        .into(),
                );
            } else {
                *last_talk_end = now;
                *idx += 1;
            }
            *pb = None;
            let _ = c.command(Command::SetExpression(Expression::Neutral), now);
            *phase = Phase::Gap {
                until: now + cfg.gap_ms,
            };
            return Flow::Next;
        }
        turn.timing.mark(Mark::Recognized, now);
        // r133: 最初の字の時刻は、返事が届いた時刻から「終わり − 最初の字」だけ戻す（同じ時計の差なのでずれない）
        if let Some(f) = r.first_ms {
            let back = r.ms.saturating_sub(f) as u64;
            turn.timing.mark(Mark::LlmFirst, now.saturating_sub(back));
        }
        turn.think_ms = Some(r.ms);
        turn.from_llm = r.from_llm;
        turn.mix = r.mix;
        turn.spoken_mix = r.spoken_mix;
        if r.mix.is_some() || r.raw.chars().count() > r.text.chars().count() + 2 {
            log.line(format!(
                "生の返事（{}）: {}",
                r.mix.unwrap_or("まざりなし"),
                log.said(&r.raw.replace('\n', " "))
            ));
        }
        *reply = r.text;
        // r109: 朝の一言のあとに、まとめの話題の決めた文を足す
        if ext_now.is_some() {
            if let Some(t) = digest_tail.take() {
                reply.push_str(&t);
            }
        }
        if let Some(t) = dg_tail.take() {
            reply.push_str(&t);
        }
        // r48: 返事をしたターンだけを保存（知らせ・イベントは保存しない）
        if notice.is_none() && ext_now.is_none() && !*story_now {
            // r100: 返事をしたやり取りを前のやり取りに足す（LLM の返事だけ）
            if let (true, true, Some(h)) =
                (hist_n > 0, r.from_llm, turn.heard.as_deref())
            {
                if !h.trim().is_empty() {
                    conv_hist.push(h, reply, now, hist_n);
                }
            }
            // r129: 聞き返したやり取りは崩れた聞き取りなので、記憶には残さない
            let asked_back = reply == crate::reply::ASK_BACK;
            if let (Some(m), Some(h)) = (cfg.memory.as_mut(), turn.heard.as_deref()) {
                let mut notes = Vec::new();
                if asked_back {
                    m.note_asked_back(&mut notes);
                } else {
                    m.record_turn(h, reply, &mut notes);
                    turn.remembered = true;
                }
                notes.into_iter().for_each(|n| log.line(n));
            }
        }
        log.line(format!(
            "{}（{}、{} ms{}）: {}",
            if notice.is_some() {
                "知らせの文"
            } else if ext_now.is_some() {
                "イベントの文"
            } else if *story_now {
                "お話の文"
            } else {
                "返答の文"
            },
            if r.from_llm {
                "LLM"
            } else if notice.is_some() || ext_now.is_some() {
                "決めた言い方に戻した"
            } else {
                "固定の返事に戻した"
            },
            r.ms,
            r.note
                .as_ref()
                .map(|n| format!("、{n}"))
                .unwrap_or_default(),
            log.said(reply)
        ));
        if !r.from_llm {
            if let Some(n) = r.note {
                *last_error = Some((n, now));
            }
        }
        if let Some((e, at)) = turn.early.take() {
            let same = voice.continue_after(&e, reply);
            log.line(format!(
                "流れ: 全文が揃った（先に作り始めてから {} ms）。最初の区切りは全文の区切りと{}",
                r.ms.saturating_sub(at as u128),
                if same { "同じ" } else { "違う（先に作った区切りを最初に話し、全文の 2 つ目からを続ける）" }
            ));
        } else if *story_now {
            let say = story_say(story_look, reply);
            voice.arm_join(true);
            begin_voice(voice, &say, log, now, last_error);
        } else {
            // r116: 外のイベントの一言は、区切りを全部作り終えてから鳴らす
            if ext_now.is_some() && cfg.ext_voice_gather {
                turn.gather =
                    Some(crate::voice::Gather::new(crate::voice::EXT_GATHER_MAX_MS));
            }
            begin_voice(voice, reply, log, now, last_error);
        }
        *phase = Phase::Speaking;
    }
    Flow::Go
}
