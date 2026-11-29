use super::*;

pub(super) fn unix_now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SleepyClock {
    pub(super) hours: Option<crate::mood::SleepyHours>,
    pub(super) offset_s: i64,
}

impl SleepyClock {
    pub(super) fn at(&self, unix_s: i64) -> bool {
        self.hours
            .is_some_and(|w| w.is_active_at(unix_s, self.offset_s))
    }
    pub(super) fn now(&self) -> bool {
        self.hours.is_some() && self.at(unix_now_s())
    }
}

#[cfg(feature = "live2d")]
fn load_backdrop(
    win: Option<&WindowParts>,
    bg: Option<&crate::backdrop::BackdropCfg>,
    log: &mut Logger,
) -> Option<crate::backdrop::Backdrop> {
    let ((_, _, canvas, _, _), bg_cfg) = (win?, bg?);
    match crate::backdrop::Backdrop::load(bg_cfg, canvas.width, canvas.height) {
        Ok((bd, notes)) => {
            for n in notes {
                log.line(n);
            }
            Some(bd)
        }
        Err(e) => {
            log.line(format!("背景（r150）: 読めないため背景なしで続ける: {e}"));
            None
        }
    }
}

#[cfg(not(feature = "live2d"))]
fn load_backdrop(
    _win: Option<&WindowParts>,
    _bg: Option<&crate::backdrop::BackdropCfg>,
    _log: &mut Logger,
) -> Option<crate::backdrop::Backdrop> {
    None
}

pub(super) fn look_setup(
    win: Option<&WindowParts>,
    bg: Option<&crate::backdrop::BackdropCfg>,
    hours: Option<crate::mood::SleepyHours>,
    log: &mut Logger,
) -> (Option<crate::backdrop::Backdrop>, SleepyClock) {
    let backdrop = load_backdrop(win, bg, log);
    let offset_s = if backdrop.is_some() || hours.is_some() {
        match crate::notice::local_offset_s() {
            Some(off) => {
                if backdrop.is_some() {
                    log.line(format!("背景（r150）: 地域の時差 {off} 秒"));
                }
                off
            }
            None => {
                if backdrop.is_some() {
                    log.line("背景（r150）: 地域の時差が取れないため 0 秒（UTC）を使う".into());
                }
                0
            }
        }
    } else {
        0
    };
    if let Some(w) = hours {
        log.line(format!(
            "眠い時間帯（r156）: {}（時差 {} 秒）",
            w.describe(),
            offset_s
        ));
    }
    (backdrop, SleepyClock { hours, offset_s })
}

pub(super) fn fixed_look(
    turn: &mut Turn,
    c: &mut Conductor,
    feeling: Emotion,
    hand: Option<Hand>,
    now: u64,
) {
    turn.felt = true;
    turn.feeling = feeling;
    if let Some(h) = hand {
        turn.hand = h;
    }
    let _ = c.command(Command::SetExpression(turn.feeling.expression()), now);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_sleepy_hours_is_never_sleepy() {
        let s = SleepyClock {
            hours: None,
            offset_s: 9 * 3600,
        };
        assert!(!s.now());
        assert!(!s.at(0));
    }

    #[test]
    fn fixed_look_sets_feeling_and_keeps_hand_unless_given() {
        let mut c = Conductor::new(MachineTiming::default());
        let mut t = Turn::default();
        let before = t.hand;
        fixed_look(&mut t, &mut c, Emotion::Happy, None, 0);
        assert!(t.felt);
        assert_eq!(t.feeling, Emotion::Happy);
        assert_eq!(t.hand, before);
        fixed_look(&mut t, &mut c, Emotion::Calm, Some(Hand::Chest), 0);
        assert_eq!((t.feeling, t.hand), (Emotion::Calm, Hand::Chest));
    }
}
