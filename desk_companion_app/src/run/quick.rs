use super::*;

pub(super) fn poll_music(live: Option<&mut LiveCfg>, phase: &Phase, log: &mut Logger) {
    let Some(l) = live else { return };
    if l.music.is_none() {
        return;
    }
    let listening = l.mic.as_ref().is_some_and(|m| m.in_speech());
    let speaking = matches!(phase, Phase::Speaking);
    let Some(m) = l.music.as_mut() else { return };
    for n in m.sync(listening, speaking) {
        log.line(n);
    }
}

fn music_voice(
    live: Option<&mut LiveCfg>,
    heard: Option<&str>,
    log: &mut Logger,
) -> Option<crate::music::Answer> {
    let ans = live?.music.as_mut()?.hear(heard?)?;
    for n in &ans.notes {
        log.line(n.clone());
    }
    Some(ans)
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Quick {
    pub(super) what: &'static str,
    pub(super) text: String,
    pub(super) feeling: Emotion,
    pub(super) hand: Option<Hand>,
}

pub(super) fn quick_voice(
    live: Option<&mut LiveCfg>,
    heard: Option<&str>,
    sleepy: &SleepyClock,
    log: &mut Logger,
) -> Option<Quick> {
    let l = live?;
    if let Some(ans) = music_voice(Some(&mut *l), heard, log) {
        let f = if ans.happy {
            Emotion::Happy
        } else {
            Emotion::Calm
        };
        return Some(Quick {
            what: "音楽",
            text: ans.say,
            feeling: mood::with_sleepy_hours(f, sleepy.now()),
            hand: None,
        });
    }
    if let Some((i, text)) = timer_voice(Some(&mut *l), heard, log) {
        let f = if matches!(i, crate::timer::Intent::Set(_)) {
            Emotion::Happy
        } else {
            Emotion::Calm
        };
        return Some(Quick {
            what: "声のタイマー",
            text,
            feeling: mood::with_sleepy_hours(f, sleepy.now()),
            hand: None,
        });
    }
    let (i, text) = pomo_voice(Some(l), heard, log)?;
    let (f, hand) = pomo_intent_look(i);
    Some(Quick {
        what: "ポモドーロ",
        text,
        feeling: mood::with_sleepy_hours(f, sleepy.now()),
        hand,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CueFrom {
    Timer,
    Med,
    Pomo,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct OwnCue {
    pub(super) from: CueFrom,
    pub(super) text: String,
    pub(super) feeling: Emotion,
    pub(super) hand: Option<Hand>,
}

impl OwnCue {
    pub(super) fn what(&self) -> &'static str {
        match self.from {
            CueFrom::Timer => "声のタイマー",
            CueFrom::Med => "お薬",
            CueFrom::Pomo => "ポモドーロ",
        }
    }

    pub(super) fn head(&self, live: Option<&LiveCfg>, log: &Logger) -> String {
        match self.from {
            CueFrom::Timer => format!(
                "--- 声のタイマーの一言（r144）: {} ---",
                log.said(&self.text)
            ),
            CueFrom::Med => format!("--- お薬の一言: {} ---", log.said(&self.text)),
            CueFrom::Pomo => format!(
                "--- ポモドーロの一言（r107、{}）: {} ---",
                pomo_status(live),
                log.said(&self.text)
            ),
        }
    }
}

pub(super) fn take_own_cue(
    live: Option<&mut LiveCfg>,
    story_busy: bool,
    sleepy: &SleepyClock,
    log: &mut Logger,
) -> Option<OwnCue> {
    let l = live?;
    if let Some(text) = timer_take_cue(Some(&mut *l)) {
        return Some(OwnCue {
            from: CueFrom::Timer,
            text,
            feeling: Emotion::Happy,
            hand: None,
        });
    }
    if let Some(text) = (!story_busy).then(|| med_take_cue(Some(&mut *l))).flatten() {
        return Some(OwnCue {
            from: CueFrom::Med,
            text,
            feeling: Emotion::Calm,
            hand: None,
        });
    }
    let (cue, text) = pomo_take_cue(Some(l), log)?;
    let (f, hand) = pomo_cue_look(cue);
    Some(OwnCue {
        from: CueFrom::Pomo,
        text,
        feeling: mood::with_sleepy_hours(f, sleepy.now()),
        hand,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_answer_without_live() {
        let mut log = Logger::new(None, Instant::now());
        let s = SleepyClock {
            hours: None,
            offset_s: 0,
        };
        assert_eq!(
            quick_voice(None, Some("タイマー止めて"), &s, &mut log),
            None
        );
        assert_eq!(take_own_cue(None, false, &s, &mut log), None);
    }

    #[test]
    fn cue_names_match_the_old_labels() {
        let mk = |from| OwnCue {
            from,
            text: "休憩しよう".into(),
            feeling: Emotion::Happy,
            hand: None,
        };
        assert_eq!(mk(CueFrom::Timer).what(), "声のタイマー");
        assert_eq!(mk(CueFrom::Med).what(), "お薬");
        assert_eq!(mk(CueFrom::Pomo).what(), "ポモドーロ");
        let mut log = Logger::new(None, Instant::now());
        log.text = true;
        assert_eq!(
            mk(CueFrom::Timer).head(None, &log),
            "--- 声のタイマーの一言（r144）: 「休憩しよう」 ---"
        );
        assert_eq!(
            mk(CueFrom::Med).head(None, &log),
            "--- お薬の一言: 「休憩しよう」 ---"
        );
        assert_eq!(
            mk(CueFrom::Pomo).head(None, &log),
            "--- ポモドーロの一言（r107、）: 「休憩しよう」 ---"
        );
    }
}
