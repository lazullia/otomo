//! r107: ポモドーロの時刻を進める部分（区切りの一言は待っている間に話す。話す部分は run の中）

use super::*;

/// 時刻を進める。作業を終えたら、記憶には種類と回数だけ数える。
/// 作業の間は、知らせ（集中中と同じ）と外のイベント（priority high を除く）を控える印を合わせる
pub(super) fn pomo_tick(
    live: Option<&mut LiveCfg>,
    memory: Option<&mut crate::memory::Memory>,
    log: &mut Logger,
) {
    let Some(l) = live else { return };
    let Some(p) = l.pomodoro.as_mut() else { return };
    let mut memory = memory;
    let t = p.clock.now();
    for cue in p.tick(t) {
        use crate::pomodoro::Cue;
        let what = match cue {
            Cue::Break => "作業を終えて休憩に入った",
            Cue::LongBreak => "作業を終えて長い休憩に入った",
            _ => "休憩を終えて作業に戻った",
        };
        log.line(format!(
            "ポモドーロ（r107）: {what}（{}、{}、終えた作業 {} 回）",
            p.clock.hhmm(t),
            p.status(t),
            p.done()
        ));
        if matches!(cue, Cue::Break | Cue::LongBreak) {
            if let Some(m) = memory.as_deref_mut() {
                let mut notes = Vec::new();
                m.count_event("pomodoro", &mut notes);
                notes.into_iter().for_each(|n| log.line(n));
            }
        }
    }
    let quiet = p.quiet();
    if let Some(ic) = l.inbox.as_mut() {
        ic.gate.pomodoro = quiet;
    }
    if let Some(x) = l.ext.as_mut() {
        x.gate.focus = quiet;
    }
}

/// 区切りの一言を 1 つ取る（取った区切りは、話さなくても済んだことにする）。
/// 黙らせている（M）間は記録に書くだけで声にしない
pub(super) fn pomo_take_cue(
    live: Option<&mut LiveCfg>,
    log: &mut Logger,
) -> Option<(crate::pomodoro::Cue, String)> {
    let l = live?;
    let muted = l
        .inbox
        .as_ref()
        .is_some_and(|ic| ic.gate.muted(ic.clock.now()));
    let p = l.pomodoro.as_mut()?;
    let cue = p.take_cue()?;
    if muted {
        log.line(format!(
            "ポモドーロ（r107）: 黙らせている（M）ので、区切りの一言は声にしない（{}）",
            p.status(p.clock.now())
        ));
        return None;
    }
    Some((cue, p.cue_text(cue)))
}

/// r144: 声のタイマーの時刻を進める（時間になったら記録に書く。一言は待っている間に話す）
pub(super) fn timer_tick(live: Option<&mut LiveCfg>, log: &mut Logger) {
    let Some(v) = live.and_then(|l| l.timer.as_mut()) else {
        return;
    };
    let t = v.clock.now();
    if v.tick(t) {
        log.line(format!(
            "声のタイマー（r144）: 時間になった（{}）。空いたときに知らせる",
            v.clock.hhmm(t)
        ));
    }
}

/// r144: 声のタイマーの時間になった一言を 1 つ取る。黙らせている（M）間は取らずに残す（黙らせるのが終わったら話す）
pub(super) fn timer_take_cue(live: Option<&mut LiveCfg>) -> Option<String> {
    let l = live?;
    let muted = l
        .inbox
        .as_ref()
        .is_some_and(|ic| ic.gate.muted(ic.clock.now()));
    let v = l.timer.as_mut()?;
    if muted || !v.has_cue() {
        return None;
    }
    v.take_cue()
}

/// r144: 聞き取った文が声のタイマーの頼みなら、決めた文で答える（LLM には渡さない）。ポモドーロより先に見る
/// （「タイマーあと何分？」をポモドーロの残りと取らないため）
pub(super) fn timer_voice(
    live: Option<&mut LiveCfg>,
    heard: Option<&str>,
    log: &mut Logger,
) -> Option<(crate::timer::Intent, String)> {
    use crate::timer::Intent;
    let (h, l) = (heard?, live?);
    let pomo_running = l.pomodoro.as_ref().is_some_and(|p| p.running());
    let v = l.timer.as_mut()?;
    let i = crate::timer::intent(h, v.running(), pomo_running)?;
    let t = v.clock.now();
    let text = v.answer(i, t);
    log.line(format!(
        "声のタイマー（r144）: 声の頼み（{}）に決めた文で答える（{}）",
        match i {
            Intent::Set(s) => format!("かけて {}", crate::timer::say_len(s)),
            Intent::TooLong => "長すぎる".into(),
            Intent::Cancel => "止めて".into(),
            Intent::Remaining => "あと何分".into(),
        },
        v.status(t)
    ));
    Some((i, text))
}

/// r144: 画面の下に出す声のタイマーの残り（ポモドーロが動いていればポモドーロを出すので None）
#[cfg_attr(not(feature = "live2d"), allow(dead_code))]
pub(super) fn timer_view(live: Option<&LiveCfg>) -> Option<desk_companion_proto::look::TimerView> {
    let l = live?;
    if l.pomodoro.as_ref().is_some_and(|p| p.running()) {
        return None;
    }
    l.timer.as_ref().and_then(|v| v.view(v.clock.now()))
}

/// 区切りの一言の表情と手（休憩・始めはにこにこ、再開・止めは穏やか。始めは胸に手）
pub(super) fn pomo_cue_look(cue: crate::pomodoro::Cue) -> (Emotion, Option<Hand>) {
    use crate::pomodoro::Cue;
    let feeling = match cue {
        Cue::Break | Cue::LongBreak | Cue::Started => Emotion::Happy,
        Cue::Resume | Cue::Stopped => Emotion::Calm,
    };
    (feeling, (cue == Cue::Started).then_some(Hand::Chest))
}

/// 今の様子（記録用）。ポモドーロが無ければ空
pub(super) fn pomo_status(live: Option<&LiveCfg>) -> String {
    live.and_then(|l| l.pomodoro.as_ref())
        .map(|p| p.status(p.clock.now()))
        .unwrap_or_default()
}

/// 聞き取った文がポモドーロの声の頼みなら、決めた文で答える（LLM には渡さない）。どの頼みかを記録に書く
pub(super) fn pomo_voice(
    live: Option<&mut LiveCfg>,
    heard: Option<&str>,
    log: &mut Logger,
) -> Option<(crate::pomodoro::Intent, String)> {
    use crate::pomodoro::Intent;
    let (h, p) = (heard?, live?.pomodoro.as_mut()?);
    let i = crate::pomodoro::intent(h, p.running())?;
    let t = p.clock.now();
    let text = p.answer(i, t);
    let what = match i {
        Intent::Start => "始めて".to_string(),
        Intent::StartFor(m) => format!("始めて {m}分"),
        Intent::Stop => "止めて".to_string(),
        Intent::Remaining => "あと何分".to_string(),
        Intent::SkipBreak => "休憩スキップ".to_string(),
    };
    log.line(format!(
        "ポモドーロ（r107）: 声の頼み（{what}）に決めた文で答える（{}）",
        p.status(t)
    ));
    Some((i, text))
}

/// 声の頼みに答えるときの表情と手（始めてはにこにこで胸に手、ほかは穏やか）
pub(super) fn pomo_intent_look(i: crate::pomodoro::Intent) -> (Emotion, Option<Hand>) {
    use crate::pomodoro::Intent;
    if matches!(i, Intent::Start | Intent::StartFor(_)) {
        (Emotion::Happy, Some(Hand::Chest))
    } else {
        (Emotion::Calm, None)
    }
}

/// r108: 画面の下に出すポモドーロの残り（動いていなければ `None`）
#[cfg_attr(not(feature = "live2d"), allow(dead_code))]
pub(super) fn pomo_view(live: Option<&LiveCfg>) -> Option<desk_companion_proto::look::TimerView> {
    live.and_then(|l| l.pomodoro.as_ref())
        .and_then(|p| p.view(p.clock.now()))
}

/// 夜のお薬: 時刻を進め、席に着いた・戻ってきたことを渡す（一言は待っている間に話す）
pub(super) fn med_tick(live: Option<&mut LiveCfg>, log: &mut Logger) {
    let Some(l) = live else { return };
    let arrived = l.ext.as_mut().and_then(|x| x.arrived.take());
    let Some(m) = l.medicine.as_mut() else { return };
    let t = m.clock.now();
    if arrived.is_some() {
        if let Some(n) = m.arrived(t) {
            log.line(n);
        }
    }
    m.tick(t).into_iter().for_each(|n| log.line(n));
}

/// 夜のお薬の一言を 1 つ取る。黙らせている（M）間は取らずに残す
pub(super) fn med_take_cue(live: Option<&mut LiveCfg>) -> Option<String> {
    let l = live?;
    let muted = l
        .inbox
        .as_ref()
        .is_some_and(|ic| ic.gate.muted(ic.clock.now()));
    let m = l.medicine.as_mut()?;
    if muted || !m.has_cue() {
        return None;
    }
    let t = m.clock.now();
    m.take_cue(t)
}

/// 聞き取った文が時刻の差し替え（「明日のお薬を21時にして」）なら、決めた文で答える。
/// 替えたらお薬・ラジオ・夜のふりかえりに渡し直し、お薬なら Discord（オーナーだけの所）にも書く（記録に聞いた文は書かない）
pub(super) fn sched_voice(
    live: Option<&mut LiveCfg>,
    heard: Option<&str>,
    log: &mut Logger,
) -> Option<String> {
    use crate::schedule::{Slot, Slots, Target};
    let (h, l) = (heard?, live?);
    let store = l.schedule.as_mut()?;
    let ask = crate::schedule::parse(h)?;
    let t = store.clock.now();
    let today = store.day_of(t);
    let slots = Slots {
        medicine: l.medicine.as_ref().map(|m| Slot {
            base: m.usual_at(),
            range: (crate::schedule::MEDICINE_FROM, m.stop_min()),
            done_today: m.taken_on(&today),
        }),
        radio: l.radio.as_ref().map(|r| Slot {
            base: r.at_min,
            range: crate::schedule::RADIO_RANGE,
            done_today: r.fired_today(t),
        }),
        evening: l.evening.as_ref().map(|e| Slot {
            base: e.at_min,
            range: crate::schedule::EVENING_RANGE,
            done_today: e.done_on(t),
        }),
    };
    let (text, change) = crate::schedule::answer(store, ask, slots, t);
    let Some(ch) = change else {
        log.line("時刻の差し替え: 決めた文で答える（替えていない）".into());
        return Some(text);
    };
    let what = match ch.min {
        Some(m) => format!("{:02}:{:02} にした", m / 60, m % 60),
        None => "いつもどおりに戻した".into(),
    };
    let day = crate::schedule::say_key(&ch.date);
    log.line(format!("時刻の差し替え: {day} の{}を{what}", ch.target.label()));
    match ch.target {
        Target::Medicine => {
            let v = store.for_target(Target::Medicine);
            if let Some(m) = l.medicine.as_mut() {
                m.set_overrides(v);
                match m.report_change(&ch.date, ch.min, t) {
                    Ok(true) => log.line("時刻の差し替え: Discord に書いた".into()),
                    Ok(false) => {}
                    Err(e) => log.line(format!("時刻の差し替え: Discord に書けなかった（{e}）")),
                }
            }
        }
        Target::Radio => {
            let v = store.for_target(Target::Radio);
            if let Some(r) = l.radio.as_mut() {
                r.set_overrides(v);
            }
        }
        Target::Evening => {
            let v = store.for_target(Target::Evening);
            if let Some(e) = l.evening.as_mut() {
                e.set_overrides(v);
            }
        }
    }
    Some(text)
}

/// 聞き取った文が夜のお薬のことなら、決めた文で答える（LLM には渡さない。記録に聞いた文は書かない）
pub(super) fn med_voice(
    live: Option<&mut LiveCfg>,
    heard: Option<&str>,
    log: &mut Logger,
) -> Option<(crate::medicine::Intent, String)> {
    let (h, m) = (heard?, live?.medicine.as_mut()?);
    let t = m.clock.now();
    let (i, text, notes) = m.answer_with_notes(h, t)?;
    notes.into_iter().for_each(|n| log.line(n));
    log.line(format!(
        "お薬: 声の答え（{}）に決めた文で答える（{}）",
        match i {
            crate::medicine::Intent::Took => "飲んだ",
            crate::medicine::Intent::NotYet => "まだ",
            crate::medicine::Intent::Ask => "飲んだっけ",
        },
        m.status(t)
    ));
    Some((i, text))
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::pomodoro::{Cue, Intent};

    #[test]
    fn looks_match_the_old_choices() {
        assert_eq!(
            pomo_cue_look(Cue::Started),
            (Emotion::Happy, Some(Hand::Chest))
        );
        assert_eq!(pomo_cue_look(Cue::Break), (Emotion::Happy, None));
        assert_eq!(pomo_cue_look(Cue::LongBreak), (Emotion::Happy, None));
        assert_eq!(pomo_cue_look(Cue::Resume), (Emotion::Calm, None));
        assert_eq!(pomo_cue_look(Cue::Stopped), (Emotion::Calm, None));
        assert_eq!(
            pomo_intent_look(Intent::Start),
            (Emotion::Happy, Some(Hand::Chest))
        );
        assert_eq!(
            pomo_intent_look(Intent::StartFor(50)),
            (Emotion::Happy, Some(Hand::Chest))
        );
        assert_eq!(pomo_intent_look(Intent::Stop), (Emotion::Calm, None));
        assert_eq!(pomo_intent_look(Intent::Remaining), (Emotion::Calm, None));
        assert_eq!(pomo_intent_look(Intent::SkipBreak), (Emotion::Calm, None));
    }
}
