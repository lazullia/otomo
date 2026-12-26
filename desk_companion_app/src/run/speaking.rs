//! 話している間（`Phase::Speaking`）の 1 回分。声の区切りを流す・口の動き・割り込みの見張り・止めて・話し終え

use super::*;

/// 話している間に触る、`run` の持ち物
pub(super) struct Speak<'a> {
    pub cfg: &'a mut Config,
    pub voice: &'a mut dyn VoiceSource,
    pub log: &'a mut Logger,
    pub phase: &'a mut Phase,
    pub turn: &'a mut Turn,
    pub lip: &'a mut StreamLip,
    pub pb: &'a mut Option<StreamPlayback>,
    pub last_talk_end: &'a mut u64,
    pub reply: &'a mut String,
    pub c: &'a mut Conductor,
    pub idx: &'a mut usize,
    pub sent_rate: &'a mut u32,
    pub story_now: &'a mut bool,
    pub script_now: &'a mut bool,
    pub notice: &'a mut Option<Vec<(String, String)>>,
    pub guess: &'a mut NextGuess,
    pub duck: &'a mut Option<u64>,
    pub bc_wait: &'a mut Option<desk_companion_proto::audio::AudioBuffer>,
    pub latency: &'a mut Latency,
    pub last_title: &'a mut u64,
    pub last_lip_rebuild: &'a mut u64,
    pub ext_now: &'a mut Option<crate::ext::ExtEvent>,
    pub pomo_now: &'a mut Option<&'static str>,
    pub out: &'a mut OutSlot,
    pub notice_digest: &'a mut bool,
    pub evening_now: &'a mut bool,
    pub conv_hist: &'a mut ConvHistory,
    pub barge_listen: &'a mut bool,
    pub voice_rate: &'a mut u32,
    pub script_cmd_cut: &'a mut bool,
    pub radio_now: &'a mut bool,
    pub last_error: &'a mut Option<(String, u64)>,
    pub draining: &'a mut Option<u64>,
    pub cut_now: &'a mut bool,
    pub results: &'a mut Vec<RunResult>,
    pub notice_sounds: &'a mut usize,
    pub held_frag: &'a mut Option<(String, u64)>,
    pub barge_tail: &'a mut Option<String>,
    pub rec: Option<&'a RecWorker>,
    pub t0: Instant,
    pub now: u64,
    pub hist_n: usize,
    pub story_look: &'a StoryLook,
    pub sleepy: &'a SleepyClock,
    pub web_story_audio: bool,
    pub web_all_audio: bool,
    pub hold_frag_on: bool,
    pub web: &'a Option<crate::web_view::WebView>,
}

pub(super) fn step(x: Speak<'_>) -> Flow {
    let Speak {
        cfg,
        voice,
        log,
        phase,
        turn,
        lip,
        pb,
        last_talk_end,
        reply,
        c,
        idx,
        sent_rate,
        story_now,
        script_now,
        notice,
        guess,
        duck,
        bc_wait,
        latency,
        last_title,
        last_lip_rebuild,
        ext_now,
        pomo_now,
        out,
        notice_digest,
        evening_now,
        conv_hist,
        barge_listen,
        voice_rate,
        script_cmd_cut,
        radio_now,
        last_error,
        draining,
        cut_now,
        results,
        notice_sounds,
        held_frag,
        barge_tail,
        rec,
        t0,
        now,
        hist_n,
        story_look,
        sleepy,
        web_story_audio,
        web_all_audio,
        hold_frag_on,
        web,
    } = x;
    if *cut_now {
        // r20: 黙らせるキー。今の声を止める（割り込みではない。マイクは止めたまま）
        *cut_now = false;
        let pos = pb.as_ref().map(|p| p.position_ms()).unwrap_or(0);
        *pb = None;
        // r160: iPad の頁に積んである今の段の声もすぐ止める（Mac の出口を閉じるだけでは、頁に並べた先は鳴り続ける）
        if let Some(v) = web.as_ref() {
            v.cut_audio();
        }
        turn.gap.drop_pending();
        c.extend_speech(lip.track(), Some(0));
        if turn.timing.get(Mark::VoiceDone).is_none() {
            *draining = Some(now);
        }
        log.line(format!(
            "{}で声を止めた（{pos} ms まで鳴らした）",
            if *script_cmd_cut {
                "読み上げの頁の頼み"
            } else {
                "黙らせるキー"
            }
        ));
        story_stop(story_now, voice, cfg.live.as_mut(), "声を止めた", log);
        if std::mem::take(script_now) {
            // r159: 頁の頼み（止める・一時停止・替える）は受け取ったときに済んでいる。黙らせるキーなら読み上げもやめる
            let by_page = std::mem::take(script_cmd_cut);
            if let Some(n) = cfg.script_read.as_mut().and_then(|s| s.cut(!by_page)) {
                log.line(n);
            }
            *last_talk_end = now;
        } else if std::mem::take(radio_now) {
            // r55: ラジオの一言は今日はもう流さない（話し始めに印を付けた）
            *last_talk_end = now;
            *last_title = 0;
            log.line(
                "ラジオの一言を止めた（ON AIR を消した。今日はもう流さない）".into(),
            );
        } else if std::mem::take(evening_now) {
            // r155: 夜のふりかえりは言い直さない（話し始めに今日の印を付けた）
            *last_talk_end = now;
            *last_title = 0;
            log.line("夜のふりかえりを止めた（今日はもう話さない）".into());
        } else if let Some(what) = pomo_now.take() {
            // r107: ポモドーロの一言は言い直さない（段はもう替わっている）。r144: 声のタイマーも
            *last_talk_end = now;
            log.line(format!("{what}の一言を止めた（言い直さない）"));
        } else if notice.take().is_some() | ext_now.take().is_some() {
            log.line(
                "知らせは読んだ印を付けずに残した（黙らせるのが終わったら話す）".into(),
            );
        } else {
            *last_talk_end = now;
            *idx += 1;
        }
        lip.wipe();
        turn.started_speech = false;
        turn.react = None;
        turn.feeling = Emotion::Calm;
        let _ = c.command(Command::SetExpression(Expression::Neutral), now);
        *phase = Phase::Gap {
            until: now + cfg.gap_ms,
        };
        return Flow::Next;
    }
    // r54: 割り込み（--barge-in。マイクの回だけ）。声の出始めから guard_ms たったらマイクを開け、強い声の話し始めで止める
    let barge = cfg
        .live
        .as_ref()
        .and_then(|l| l.barge_in)
        .filter(|_| *idx >= cfg.inputs.len());
    if let Some(bi) = barge {
        let sound = turn.timing.get(Mark::SoundStart);
        let bc = cfg.live.as_ref().and_then(|l| l.barge_bc);
        // 止める理由（記録用）と、止めたあとすぐ聞き取りに渡す発話（相づちでなかった短い声）
        let mut stop: Option<(
            String,
            Option<desk_companion_proto::audio::AudioBuffer>,
        )> = None;
        match bc {
            None => {
                let fired = cfg
                    .live
                    .as_mut()
                    .and_then(|l| l.mic.as_mut())
                    .and_then(|m| barge_watch(m, bi, sound, now, barge_listen));
                if let Some((db, floor)) = fired {
                    stop = Some((
                        format!(
                            "声の強さ {db:.1} dBFS・床 {floor:.1} dB、しきい値 {:.1} dBFS",
                            bi.min_db
                        ),
                        None,
                    ));
                }
            }
            Some(bc) => {
                // r79: 相づちかを決める聞き取りの結果
                let mut verdict: Option<(bool, &'static str, usize)> = None;
                if bc_wait.is_some() {
                    if let Some(RecEvent::Probe(BC_SEQ, res, _)) =
                        rec.and_then(|r| r.try_event())
                    {
                        let text = res.unwrap_or_default();
                        let chars = crate::wake::normalize(&text).chars().count();
                        let v = bc_judge(&text, reply, hold_frag_on);
                        if v == BcJudge::Fragment {
                            // r99: 言いかけの切れ端では話を止めない。続けて話したら頭につなぐ
                            *held_frag = Some((text.clone(), now));
                        }
                        verdict = Some((v.keep(), v.why(), chars));
                        drop(text);
                    }
                }
                match verdict {
                    Some((true, why, chars)) => {
                        if let Some(mut a) = bc_wait.take() {
                            a.wipe();
                        }
                        if let Some(p) = pb.as_ref() {
                            p.set_gain(1.0);
                        }
                        *duck = None;
                        log.line(format!(
                            "割り込みでない: {why}（{chars} 字）なので音量を戻して話し続ける"
                        ));
                    }
                    Some((false, why, chars)) => {
                        stop = Some((format!("{why}（{chars} 字）"), bc_wait.take()));
                    }
                    None => {}
                }
                if stop.is_none() {
                    let ev = cfg
                        .live
                        .as_mut()
                        .and_then(|l| l.mic.as_mut())
                        .map(|m| {
                            barge_watch_bc(
                                m,
                                bi,
                                bc,
                                sound,
                                now,
                                barge_listen,
                                duck.is_some(),
                                bc_wait.is_some(),
                            )
                        })
                        .unwrap_or(BcEv::None);
                    match ev {
                        BcEv::None => {}
                        BcEv::Duck(db, floor) => {
                            if let Some(p) = pb.as_ref() {
                                p.set_gain(bc.duck);
                            }
                            *duck = Some(now);
                            log.line(format!(
                                "割り込みかも: 話している途中に声が来たので音量を下げて様子を見る（声の強さ {db:.1} dBFS・床 {floor:.1} dB）"
                            ));
                        }
                        BcEv::Stop(db, floor) => {
                            stop = Some((
                                format!(
                                    "声が {} ms を超えて続いた。声の強さ {db:.1} dBFS・床 {floor:.1} dB",
                                    bc.decide_ms
                                ),
                                None,
                            ));
                        }
                        BcEv::Short(audio, vms) => {
                            log.line(format!(
                                "割り込みかも: 短い声（声の部分 {vms} ms）が終わったので、聞き取って決める"
                            ));
                            match rec {
                                Some(r) => {
                                    r.submit_probe(audio.clone(), BC_SEQ);
                                    *bc_wait = Some(audio);
                                }
                                None => {
                                    let mut a = audio;
                                    a.wipe();
                                }
                            }
                        }
                        BcEv::Restore => {
                            if let Some(p) = pb.as_ref() {
                                p.set_gain(1.0);
                            }
                            *duck = None;
                            log.line(
                                "割り込みでない: 声が発話にならずに終わったので音量を戻す"
                                    .into(),
                            );
                        }
                    }
                }
            }
        }
        if let Some((why, then_audio)) = stop {
            *duck = None;
            let pos = pb.as_ref().map(|p| p.position_ms()).unwrap_or(0);
            let done = turn.timing.get(Mark::VoiceDone).is_some();
            let total = crate::barge::total_ms(reply, lip.duration_ms(), done);
            let tail =
                crate::barge::spoken_tail(reply, pos, total, crate::barge::TAIL_CHARS);
            *pb = None;
            turn.gap.drop_pending();
            c.extend_speech(lip.track(), Some(0));
            if !done {
                *draining = Some(now);
            }
            log.line(format!(
                "割り込み: 話している途中に声が来たので声を止めて聞く（{pos} ms まで鳴らした。{why}）"
            ));
            // r107: ポモドーロの一言は言い直さない
            *pomo_now = None;
            // r155: 夜のふりかえりも話し始めで印を付けているので言い直さない
            *evening_now = false;
            story_stop(story_now, voice, cfg.live.as_mut(), "声を止めた", log);
            if std::mem::take(script_now) {
                // r159: 台本は同じ区切りを後で読み直す（「止めて」ならこの後の聞き取りで止める）。
                // 話したところ（barge_tail）は返事の頼みに渡さない
                if let Some(n) = cfg.script_read.as_mut().and_then(|s| s.cut(false)) {
                    log.line(n);
                }
                *last_talk_end = now;
            } else if notice.take().is_some() | ext_now.take().is_some() {
                log.line(
                    "知らせは読んだ印を付けずに残した（割り込みのあとで話す）".into(),
                );
            } else {
                *last_talk_end = now;
                *idx += 1;
                *barge_tail = Some(tail).filter(|t| !t.is_empty());
                if let (true, Some(m)) = (turn.remembered, cfg.memory.as_mut()) {
                    let mut notes = Vec::new();
                    m.note_barged(&mut notes);
                    notes.into_iter().for_each(|n| log.line(n));
                }
            }
            lip.wipe();
            turn.started_speech = false;
            turn.react = None;
            turn.feeling = Emotion::Calm;
            let _ = c.command(Command::SetExpression(Expression::Neutral), now);
            // マイクは開けたまま（話し始めの途中から続けて聞く）。呼びかけへの返事の途中なら窓を開ける
            *barge_listen = false;
            open_after_barge(cfg.live.as_mut(), now, log);
            log.line(format!(
                "--- {} 回目（割り込み。マイクで聞いている）---",
                *idx + 1
            ));
            // r79: 相づちでなかった短い声は、もう話し終えているので、そのまま聞き取りに渡す
            if let (Some(audio), Some(r)) = (then_audio, rec) {
                if let Some(m) = cfg.live.as_mut().and_then(|l| l.mic.as_mut()) {
                    m.set_muted(true);
                }
                *turn = Turn::default();
                turn.timing.mark(Mark::SpeechEnd, now);
                log.line(format!(
                    "話し終え（発話 {} ms）。聞き取りに渡した（割り込みの短い声）",
                    audio.duration_ms()
                ));
                r.submit(audio);
                *pb = open_out(out, cfg.expect_rate, log);
                *phase = Phase::Recognizing;
                return Flow::Next;
            }
            *phase = Phase::Waiting;
            return Flow::Next;
        }
    }
    if !turn.felt {
        turn.felt = true;
        turn.feeling =
            mood::with_sleepy_hours(mood::classify(turn.heard.as_deref(), reply), sleepy.now());
        turn.flash = mood::flash(turn.heard.as_deref(), reply, turn.feeling);
        if turn
            .heard
            .as_deref()
            .is_some_and(crate::weather::is_weather)
        {
            turn.hand = Hand::Finger;
        }
        let _ = c.command(Command::SetExpression(turn.feeling.expression()), now);
        log.line(format!(
            "話すときの感情: {}（表情 {}）",
            turn.feeling.label(),
            turn.feeling.expression().label()
        ));
    }
    let mut ch = voice.poll();
    // r97: おやすみモードの声は小さく
    if let (true, Some((_, _, v))) = (*story_now, story_look) {
        if *v < 0.999 {
            ch.samples
                .iter_mut()
                .for_each(|s| *s = (*s as f32 * v.clamp(0.0, 1.0)) as i16);
        }
    }
    if ch.rate != 0 && *voice_rate == 0 {
        *voice_rate = ch.rate;
    }
    if !ch.samples.is_empty() {
        turn.chunks += 1;
        turn.glc.add(&ch.samples, ch.rate);
        // r23b: 区切りの終わりの様子（数だけ）と、切れているときの下げ
        if ch.rate > 0 {
            let t = crate::glitch::tail(&ch.samples, ch.rate);
            let faded =
                crate::glitch::fade_tail(&mut ch.samples, ch.rate, cfg.tail_fade_ms);
            log.line(format!(
                "区切りの終わり: {chunks} 番目（{}）、声 {} ms、最後 10 ms {:.1} dBFS（その前の 50 ms から {:.1} dB 下がる）、最後の標本 {}、切れ {}、下げた {}",
                if voice.next_chars().is_some() { "途中" } else { "最後" },
                ch.samples.len() as u64 * 1000 / ch.rate as u64,
                t.last_db,
                t.drop_db,
                t.last_abs,
                if t.cut() { "あり" } else { "なし" },
                if faded {
                    format!(
                        "はい（下げた後の最後 10 ms {:.1} dBFS）",
                        crate::glitch::tail(&ch.samples, ch.rate).last_db
                    )
                } else {
                    "いいえ".into()
                },
chunks = turn.chunks));
        }
        if turn.chunks == 2 {
            if let Some((t0, n)) = turn.learn_from.take() {
                guess.learn(n, now.saturating_sub(t0));
            }
        }
    }
    // r116: 外のイベントの一言は、区切りを全部作り終えるまで集め、1 つの声として渡す（文の間を空けない）
    if let Some(g) = turn.gather.as_mut() {
        let was = g.released.is_some();
        ch = g.push(ch, now);
        if let (false, Some(done)) = (was, g.released) {
            log.line(format!(
                "知らせの一言の区切りを{}から出し始めた（{} 区切り、最初の区切りが届いてから {} ms、r116）",
                if done {
                    "全部作り終えて"
                } else {
                    "待つ上限まで集めて"
                },
                g.pieces,
                g.waited_ms(now).unwrap_or(0)
            ));
        }
    }
    // r21: 待っていた最初の区切りは、次が届いた・作り終えた・時間が来たときに、届いた分の前に付けて渡す
    let mut released = false;
    if let Some((_, _, until)) = turn.held_first.as_ref() {
        if !ch.samples.is_empty() || ch.done || now >= *until {
            let (mut first, _, _) = turn.held_first.take().unwrap();
            log.line(format!(
                "最初の区切りを待ってから出し始めた（{}）",
                if ch.samples.is_empty() {
                    if ch.done {
                        "作り終えた"
                    } else {
                        "待つ時間が来た"
                    }
                } else {
                    "次の区切りが届いた"
                }
            ));
            first.extend_from_slice(&ch.samples);
            ch.samples = first;
            released = true;
        }
    }
    if !ch.samples.is_empty() {
        if turn.timing.mark(Mark::VoiceFirst, now) {
            log.line(format!(
                "最初の声が届いた（{} 標本、{} Hz）",
                ch.samples.len(),
                ch.rate
            ));
            if ch.rate != cfg.expect_rate || pb.is_none() {
                *pb = open_out(out, ch.rate, log);
                log.line(format!("声の出口を {} Hz で開き直した", ch.rate));
            }
        }
        if !released
            && turn.chunks == 1
            && turn.held_first.is_none()
            && turn.out_since.is_none()
            && !ch.done
            && ch.rate > 0
        {
            let ms = ch.samples.len() as u64 * 1000 / ch.rate as u64;
            let next = voice.next_chars();
            if let Some(n) = next {
                turn.learn_from = Some((now, n));
            }
            let wait = if cfg.hold_adaptive {
                let w = guess.hold_ms_with(
                    ms,
                    next,
                    cfg.hold_margin_ms,
                    cfg.hold_max_ms.min(HOLD_ADAPTIVE_MAX_MS),
                );
                log.line(format!(
                    "次の区切りの見積もり: {} 字・{} ms（実績 {} 回・比 {:.2}）、最初の区切りの声 {ms} ms",
                    next.unwrap_or(0),
                    next.map(|n| guess.estimate_ms(n)).unwrap_or(0),
                    guess.seen,
                    guess.ratio
                ));
                w
            } else {
                hold_for(ms, cfg.hold_first_ms)
            };
            if wait > 0 {
                log.line(format!(
                    "最初の区切りの声が短い（{ms} ms）ので、出し始めを最大 {wait} ms 待つ"
                ));
                turn.held_first = Some((ch.samples, ch.rate, now + wait));
                return Flow::Next;
            }
        }
        if turn.out_since.is_none() {
            turn.out_since = Some(now);
            // r77: つなぎの言葉が鳴り終えてから返事の声までの無音を、口の動きにも入れる（声と口をずらさない）
            if let Some(end) = turn.filler_end.take() {
                if now > end && ch.rate > 0 {
                    let n = ((now - end) * ch.rate as u64 / 1000) as usize;
                    lip.push(&vec![0i16; n], ch.rate);
                }
            }
        }
        // r104: おやすみモードの声は、聞いている iPad の頁があればそちらへ（Mac の出口には同じ長さの無音を入れ、
        // 話し終えの判定・口の動きはそのまま）
        let to_web = *turn.to_web.get_or_insert_with(|| {
            // r159: 台本の読み上げの声も同じ。`--web-view-all-audio` 時は通常会話も含め全発話を流す
            let want = web_all_audio || ((*story_now || *script_now) && web_story_audio);
            let on = want && web.as_ref().is_some_and(|v| v.audio_listeners() > 0);
            if on {
                log.line(if web_all_audio && !*story_now && !*script_now {
                    "声を /audio へ流す（--web-view-all-audio）".to_string()
                } else if *script_now {
                    "台本の読み上げの声を iPad の頁から鳴らす（r159）".to_string()
                } else {
                    "おやすみモードの声を iPad の頁から鳴らす（r104）".to_string()
                });
            }
            on
        });
        // r141: 次の文がまだあるなら、終わりを手元に残す（残していた前の文の終わりは前に付ける）。
        // iPad の頁へ流す声・集めて鳴らす知らせの一言は延ばさない。オフなら何もしない
        if let Some(r) = cfg.gap_stretch.filter(|_| !to_web && turn.gather.is_none()) {
            ch.samples = turn.gap.on_chunk(
                Some(r),
                std::mem::take(&mut ch.samples),
                ch.rate,
                !ch.done,
            );
        }
        lip.push(&ch.samples, ch.rate);
        if to_web {
            if let Some(v) = web.as_ref() {
                v.push_audio(ch.rate, &ch.samples);
            }
        }
        if let Some(p) = pb.as_mut() {
            if to_web {
                p.push(&vec![0i16; ch.samples.len()]);
            } else {
                p.push(&ch.samples);
            }
        }
        turn.sent.extend_from_slice(&ch.samples);
        *sent_rate = ch.rate;
        if !turn.started_speech {
            turn.started_speech = c.start_speech(lip.track(), u64::MAX, now).is_ok();
            if turn.started_speech {
                turn.react = ReactionKind::for_emotion(turn.feeling);
            }
            *last_lip_rebuild = now;
        } else if now >= *last_lip_rebuild + 100 {
            c.extend_speech(lip.track(), None);
            *last_lip_rebuild = now;
        }
    }
    // r141: 残した文の終わりを、出口の残りが少なくなったら渡す（次がまだなら延ばす）。作り終えたらそのまま
    if turn.gap.holding() {
        let buffered = pb
            .as_ref()
            .map(|p| p.queued_ms().saturating_sub(p.position_ms()));
        if let Some((s, info)) = turn.gap.on_tick(cfg.gap_stretch, buffered, ch.done) {
            if let Some(i) = info {
                log.line(format!(
                    "文の間を延ばした（r141）: 次の文の声がまだ届かない（出口の残り {} ms）ので、文の終わり {} ms を {} ms に延ばした（+{} ms、この返事で {} 回目）",
                    buffered.unwrap_or(0),
                    i.src_ms,
                    i.out_ms,
                    i.extra_ms,
                    i.nth
                ));
            }
            lip.push(&s, *sent_rate);
            if let Some(p) = pb.as_mut() {
                p.push(&s);
            }
            turn.sent.extend_from_slice(&s);
            if turn.started_speech {
                c.extend_speech(lip.track(), None);
            } else {
                turn.started_speech =
                    c.start_speech(lip.track(), u64::MAX, now).is_ok();
            }
            *last_lip_rebuild = now;
        }
    }
    if ch.done && turn.timing.mark(Mark::VoiceDone, now) {
        // r111: 返事の声の大きさも残す（前もって作る声をそろえる大きさを実際の声で決めるため）
        log.line(format!(
            "声を作り終えた（{} ms 分、届いた回数 {chunks}、大きさ {}）",
            lip.duration_ms(),
            crate::voice::level(&turn.sent, *sent_rate)
                .map(|l| l.to_string())
                .unwrap_or_else(|| "測れない".into()),
            chunks = turn.chunks
        ));
        if let Some(p) = pb.as_mut() {
            // r104: iPad の頁は少し遅れて鳴るので、Mac の出口の終わりを延ばす（マイクを開けるのを遅らせる）
            if turn.to_web == Some(true) && *sent_rate > 0 {
                p.push(&vec![
                    0i16;
                    (*sent_rate as u64 * WEB_AUDIO_TAIL_MS / 1000) as usize
                ]);
            }
            c.extend_speech(lip.track(), Some(lip.duration_ms()));
            p.finish();
        }
    }
    // r18: 声が届いたのに出口が動き出さない（位置 0 のまま）ときは、開き直して渡し直す（1 回に 2 度まで）。
    // r18 の Mac の測定で、LLM の後に出口が動かないまま打ち切りになる回があったための手当て（原因は未確認）
    if let Some(vf) = turn.out_since {
        let silent = pb
            .as_ref()
            .map(|p| p.first_sound().is_none())
            .unwrap_or(true);
        if silent
            && turn.reopened < 2
            && now >= vf + REOPEN_AFTER_MS * (turn.reopened as u64 + 1)
        {
            turn.reopened += 1;
            match out.start_stream(*sent_rate, log) {
                Ok(mut np) => {
                    np.push(&turn.sent);
                    if turn.timing.get(Mark::VoiceDone).is_some() {
                        // 作り終えたときに出口が無かったなら、口の長さもここで決める（そうしないと話し終えにならない）
                        c.extend_speech(lip.track(), Some(lip.duration_ms()));
                        np.finish();
                    }
                    log.line(format!(
                        "音の出口が{}（届いてから {} ms）。開き直して渡し直した（{reopened} 回目）",
                        if pb.is_some() { "動き出さない" } else { "開いていない" },
                        now - vf,
reopened = turn.reopened));
                    *pb = Some(np);
                }
                Err(e) => log.line(format!("音の出口を開き直せない: {e}")),
            }
        }
    }
    if let Some(p) = pb.as_ref() {
        if let Some(fs) = p.first_sound() {
            let at = fs.duration_since(t0).as_millis() as u64;
            if turn.timing.get(Mark::SoundStart).is_none()
                && turn.timing.get(Mark::VoiceFirst).is_some()
            {
                turn.timing.mark(
                    Mark::SoundStart,
                    at.max(turn.timing.get(Mark::VoiceFirst).unwrap_or(at)),
                );
                log.line("声の出始め".into());
                // r36: 1 時間の上限は実際に話した回数で数える（声の出始め）
                if let Some(ev) = ext_now.as_ref() {
                    if let Some(x) = cfg.live.as_mut().and_then(|l| l.ext.as_mut()) {
                        let t = x.clock.now();
                        x.gate.spoke_ev(t, ev);
                        // r37: 話した記録（LLM の文か、決めた言い方か）
                        if let Some(l) = x.log.as_mut() {
                            let why =
                                if turn.from_llm { "llm" } else { "llm-fallback" };
                            l.write(t, ev, why, Some(reply));
                        }
                    }
                }
                if notice.is_some() {
                    *notice_sounds += 1;
                }
            }
        }
    }
    // 音の出口が進まないとき（機器の誤りなど）に止まらないよう、声の長さ＋3 秒で打ち切る
    let stuck = turn
        .timing
        .get(Mark::VoiceDone)
        .map(|d| now > d + lip.duration_ms() + 3_000)
        .unwrap_or(false);
    if stuck {
        log.line(format!(
            "音の出口が進まない（位置 {} ms）。この回を打ち切る",
            pb.as_ref().map(|p| p.position_ms()).unwrap_or(0)
        ));
    }
    let finished = stuck
        || (turn.timing.get(Mark::VoiceDone).is_some()
            && pb.as_ref().map(|p| p.finished()).unwrap_or(true)
            && !c.is_speaking());
    if finished {
        // 2026-11-22: マイクで話しかけられた回か（席にいた印。Discord の通話・チャットは数えない）
        let local_turn = !crate::discord_audio::chat_turn()
            && !crate::discord_audio::active()
            && cfg.inputs.get(*idx).is_none();
        // Discord のチャットの回: 決まった返事の文を文字で返す（声は作っていない）
        if crate::discord_audio::chat_turn() {
            crate::discord_audio::set_chat_turn(false);
            let text = reply.trim();
            if text.is_empty() {
                log.line("Discord のチャット: 返事の文が空なので返さない".into());
            } else if crate::discord_audio::send_chat(text) {
                log.line(format!(
                    "Discord のチャット: 返事を返した（{} 字）",
                    text.chars().count()
                ));
            } else {
                log.line("Discord のチャット: bridge につながっていないので返せない".into());
            }
        }
        // r18/r36/r55: 知らせ・外のイベント・ラジオの一言は応答の時間のまとめに入れない（side に話し終えの行）
        let tts = turn.timing.breakdown().map(|b| b.text_to_sound_ms);
        let side = if notice.is_some() {
            // r18: 話し終えたら読んだ印（r20: 要約値も。中身は書かない）
            let names = notice.take().unwrap_or_default();
            if let Some(ic) = cfg.live.as_mut().and_then(|l| l.inbox.as_mut()) {
                let t = ic.clock.now();
                let outcome = match (stuck, *notice_digest) {
                    (true, _) => "cut",
                    (false, true) => "digest",
                    (false, false) => "spoken",
                };
                for (n, k) in &names {
                    ic.inbox.mark_at(n, outcome, Some(k), t);
                }
                if *notice_digest {
                    ic.gate.digest_done();
                }
            }
            let name = names
                .iter()
                .map(|x| x.0.as_str())
                .collect::<Vec<_>>()
                .join("・");
            Some(format!(
                "{}を話し終えた（{name}、文を渡してから声の出始めまで {tts:?} ms、声 {} ms）。読んだ印を付けた",
                if *notice_digest { "夜の分のまとめ" } else { "知らせ" },
                lip.duration_ms()
            ))
        } else if std::mem::take(radio_now) {
            // r55: 会話の最後のやり取りとして数える
            *last_talk_end = now;
            *last_title = 0;
            // r110: 話した一言を前のやり取りに足す（続けて聞かれたときに答えられるように）
            if hist_n > 0 {
                conv_hist.push_notice("ラジオの一言", reply, now, hist_n);
            }
            Some(format!(
                "ラジオの一言を話し終えた（ON AIR を消した。文を渡してから声の出始めまで {tts:?} ms、声 {} ms）",
                lip.duration_ms()
            ))
        } else if std::mem::take(evening_now) {
            // r155: 話した夜のふりかえりを会話の区切り・履歴に足す
            *last_talk_end = now;
            *last_title = 0;
            if hist_n > 0 {
                conv_hist.push_notice("夜のふりかえり", reply, now, hist_n);
            }
            Some(format!(
                "夜のふりかえりを話し終えた（文を渡してから声の出始めまで {tts:?} ms、声 {} ms）",
                lip.duration_ms()
            ))
        } else if let Some(what) = pomo_now.take() {
            // r107: 会話の最後のやり取りとして数える（話しかけの後の間はラジオ・知らせと同じ）
            *last_talk_end = now;
            Some(format!(
                "{what}の一言を話し終えた（文を渡してから声の出始めまで {tts:?} ms、声 {} ms）",
                lip.duration_ms()
            ))
        } else if std::mem::take(script_now) {
            // r159: 台本の読み上げ（前のやり取り・記憶には足さない）
            *last_talk_end = now;
            let n = cfg.script_read.as_mut().and_then(|s| s.spoken(now));
            Some(format!(
                "{}の声を話し終えた（文を渡してから声の出始めまで {tts:?} ms、声 {} ms）{}",
                crate::script_read::LABEL,
                lip.duration_ms(),
                n.map(|n| format!("。{n}")).unwrap_or_default()
            ))
        } else if std::mem::take(story_now) {
            voice.set_style(None);
            *last_talk_end = now;
            let n = cfg
                .live
                .as_mut()
                .and_then(|l| l.story.as_mut())
                .and_then(|s| s.spoken(reply, now));
            Some(format!(
                "おやすみモードの声を話し終えた（文を渡してから声の出始めまで {tts:?} ms、声 {} ms）{}",
                lip.duration_ms(),
                n.map(|n| format!("。{n}")).unwrap_or_default()
            ))
        } else if let Some(ev) = ext_now.take() {
            // r36: 会話の最後のやり取りとして数える
            *last_talk_end = now;
            // r110: メール・予定の知らせと朝の一言は、話した文を前のやり取りに足す
            if let (true, Some(label)) =
                (hist_n > 0, notice_label(&ev.source, &ev.kind))
            {
                conv_hist.push_notice(label, reply, now, hist_n);
                log.line(format!(
                    "前のやり取りに{label}を足した（{} 字、r110）",
                    reply.chars().count()
                ));
            }
            let done = format!(
                "外のイベントを話し終えた（{}、文を渡してから声の出始めまで {tts:?} ms、声 {} ms）",
                ev.kind,
                lip.duration_ms()
            );
            // r127: 朝の一言の後は、今日のラジオの一言をすぐ続ける
            radio_follow(cfg.live.as_mut(), &ev.kind, log);
            Some(done)
        } else {
            None
        };
        if let Some(done) = side {
            log.line(gap_line(pb.as_ref(), &turn.glc, turn.reopened));
            log.line(done);
            if let Some(e) = voice.take_error() {
                log.line(format!("声の作り手の知らせ: {e}"));
                *last_error = Some((e, now));
            }
        } else {
            *last_talk_end = now;
            if local_turn {
                if let Some(x) = cfg.live.as_mut().and_then(|l| l.ext.as_mut()) {
                    x.gate.last_local = Some(x.clock.now());
                }
            }
            let b = turn.timing.breakdown();
            let r = RunResult {
                label: match cfg.inputs.get(*idx) {
                    Some(Input::Text(_)) => "文".into(),
                    Some(Input::Heard(_)) => "聞き取った文".into(),
                    None => "マイク".into(),
                },
                heard: turn.heard.clone(),
                reply: reply.clone(),
                breakdown: b,
                voice_ms: lip.duration_ms(),
                voice_done_after_ms: match (
                    turn.timing.get(Mark::Recognized),
                    turn.timing.get(Mark::VoiceDone),
                ) {
                    (Some(r), Some(d)) => Some(d - r),
                    _ => None,
                },
                underruns: pb.as_ref().map(|p| p.underruns()).unwrap_or(0),
                chunks: turn.chunks,
                recognize_worker_ms: turn.rec_ms,
                think_ms: turn.think_ms,
                from_llm: turn.from_llm,
                mix: turn.mix,
                spoken_mix: turn.spoken_mix,
            };
            log.line(gap_line(pb.as_ref(), &turn.glc, turn.reopened));
            match &b {
                Some(b) => log.line(format!(
                    "結果: 応答の時間 {} ms（聞き取り {} ＋ 返事を考える {} ＋ 最初の声まで {} ＋ 出し始め {}）。文を渡してから声の出始めまで {} ms。2 秒以内: {}。声 {} ms、作り終えまで {:?} ms、足りなくなった回数 {}",
                    b.total_ms, b.asr_ms, b.think_ms, b.first_voice_ms, b.start_ms, b.text_to_sound_ms,
                    if b.within_2s() { "はい" } else { "いいえ" }, r.voice_ms, r.voice_done_after_ms, r.underruns
                )),
                None => log.line("結果: 区切りが揃わない".into()),
            }
            if let Some(e) = voice.take_error() {
                log.line(format!("声の作り手の知らせ: {e}"));
                *last_error = Some((e, now));
            }
            log.line(format!(
                "声の作り手の様子: {}、この処理のメモリ {}",
                voice.status().unwrap_or_else(|| "-".into()),
                rss_text(std::process::id())
            ));
            latency.record_turn(&turn.timing, turn.from_llm, r.underruns);
            // r141: --gap-stretch のときだけ、延ばした回数と合計 ms を足す（オフなら行は今までどおり）
            if cfg.gap_stretch.is_some() {
                latency.record_stretch(turn.gap.stretched, turn.gap.extra_ms);
            }
            results.push(r);
            if cfg.latency_every > 0 && latency.turns % cfg.latency_every == 0 {
                log.line(latency.line("区間の遅れ（途中）"));
            }
            *idx += 1;
        }
        *pb = None;
        lip.wipe();
        turn.react = None;
        turn.feeling = Emotion::Calm;
        let _ = c.command(Command::SetExpression(Expression::Neutral), now);
        *phase = Phase::Gap {
            until: now + cfg.gap_ms,
        };
    }
    Flow::Go
}
