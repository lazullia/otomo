//! 全体のつなぎ（E10）のうち、純粋な部分: 切り替えの部分（Machine）と口の動きの並び（LipTrack）を合わせ、
//! 時刻（または音の出口が報告する再生の位置）から、その時の状態を出す。
//! 音の出口・窓・マイクとはつながず、呼ぶ側（desk_companion_app の `run`）がつなぐ。

use crate::lipsync::LipTrack;
use crate::machine::{Command, Machine, MachineError, Timing};
use crate::state::{DisplayState, MouthShape};

#[derive(Debug, Clone)]
struct Speech {
    track: LipTrack,
    started_ms: u64,
    duration_ms: u64,
}

#[derive(Debug, Clone)]
pub struct Conductor {
    machine: Machine,
    speech: Option<Speech>,
}

impl Conductor {
    pub fn new(timing: Timing) -> Self {
        Self {
            machine: Machine::new(timing),
            speech: None,
        }
    }

    pub fn state(&self) -> DisplayState {
        self.machine.state()
    }

    pub fn is_speaking(&self) -> bool {
        self.speech.is_some()
    }

    /// r156: まばたきの間隔を変える（`Machine::set_blink_interval_ms`）
    pub fn set_blink_interval_ms(&mut self, interval_ms: u64) {
        self.machine.set_blink_interval_ms(interval_ms);
    }

    pub fn command(&mut self, cmd: Command, now_ms: u64) -> Result<DisplayState, MachineError> {
        if cmd == Command::Hide {
            self.speech = None;
        }
        self.machine.apply(cmd, now_ms)
    }

    /// 話し始める。表示していないときは受け付けない。前の話は打ち切る。
    pub fn start_speech(
        &mut self,
        track: LipTrack,
        duration_ms: u64,
        now_ms: u64,
    ) -> Result<(), MachineError> {
        if !self.machine.state().visible {
            return Err(MachineError::NotVisible);
        }
        self.machine.update(now_ms)?;
        self.speech = Some(Speech {
            track,
            started_ms: now_ms,
            duration_ms,
        });
        Ok(())
    }

    /// 話している途中で、口の並びと長さを差し替える（r5: 作りながら鳴らす声のため）。
    /// `duration_ms` が None のあいだは、声がまだ届いている途中として話を終わらせない。
    /// 話していなければ何もせず false。
    pub fn extend_speech(&mut self, track: LipTrack, duration_ms: Option<u64>) -> bool {
        match self.speech.as_mut() {
            Some(sp) => {
                sp.track = track;
                sp.duration_ms = duration_ms.unwrap_or(u64::MAX);
                true
            }
            None => false,
        }
    }

    /// 時刻だけで進める（話し始めからの経過で口を動かす）。
    pub fn tick(&mut self, now_ms: u64) -> Result<DisplayState, MachineError> {
        let pos = self
            .speech
            .as_ref()
            .map(|s| now_ms.saturating_sub(s.started_ms));
        self.step(now_ms, pos)
    }

    /// 音の出口が報告する再生の位置（ms）で口を動かす。音と口がずれないようにするため。
    pub fn tick_at_position(
        &mut self,
        now_ms: u64,
        played_ms: u64,
    ) -> Result<DisplayState, MachineError> {
        self.step(now_ms, Some(played_ms))
    }

    fn step(&mut self, now_ms: u64, pos: Option<u64>) -> Result<DisplayState, MachineError> {
        let mut s = self.machine.update(now_ms)?;
        let want = match (&self.speech, pos) {
            (Some(sp), Some(p)) if p < sp.duration_ms => Some(sp.track.mouth_at(p)),
            (Some(_), _) => {
                self.speech = None;
                Some(MouthShape::Closed)
            }
            (None, _) => None,
        };
        if let Some(m) = want {
            if m != s.mouth {
                s = self.machine.apply(Command::SetMouth(m), now_ms)?;
            }
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lipsync::{Cue, LipEvent, LipSyncConfig};
    use crate::state::{Expression, Vowel};

    fn track() -> LipTrack {
        LipTrack::build(
            &[
                LipEvent {
                    at_ms: 0,
                    cue: Cue::Vowel(Vowel::A),
                },
                LipEvent {
                    at_ms: 100,
                    cue: Cue::Vowel(Vowel::I),
                },
                LipEvent {
                    at_ms: 200,
                    cue: Cue::Silence,
                },
            ],
            LipSyncConfig::default(),
        )
        .unwrap()
    }

    #[test]
    fn speech_needs_visible() {
        let mut c = Conductor::new(Timing::default());
        assert_eq!(
            c.start_speech(track(), 300, 0),
            Err(MachineError::NotVisible)
        );
    }

    #[test]
    fn mouth_follows_track_by_time_then_closes() {
        let mut c = Conductor::new(Timing::default());
        c.command(Command::Show, 0).unwrap();
        c.start_speech(track(), 300, 1_000).unwrap();
        assert_eq!(c.tick(1_050).unwrap().mouth, MouthShape::A);
        assert_eq!(c.tick(1_150).unwrap().mouth, MouthShape::I);
        assert_eq!(c.tick(1_250).unwrap().mouth, MouthShape::Closed);
        assert!(c.is_speaking());
        assert_eq!(c.tick(1_300).unwrap().mouth, MouthShape::Closed);
        assert!(!c.is_speaking());
    }

    #[test]
    fn position_from_audio_out_wins_over_wall_clock() {
        let mut c = Conductor::new(Timing::default());
        c.command(Command::Show, 0).unwrap();
        c.start_speech(track(), 300, 0).unwrap();
        // 時計は 150ms だが、音はまだ 50ms しか出ていない（遅れ）。
        assert_eq!(c.tick_at_position(150, 50).unwrap().mouth, MouthShape::A);
        assert_eq!(c.tick_at_position(250, 120).unwrap().mouth, MouthShape::I);
    }

    #[test]
    fn idle_and_blink_keep_running_while_speaking() {
        let t = Timing::new(100, 1_000, 100).unwrap();
        let mut c = Conductor::new(t);
        c.command(Command::Show, 0).unwrap();
        c.start_speech(track(), 2_000, 0).unwrap();
        let s = c.tick(950).unwrap();
        assert_eq!(s.blink, crate::state::Blink::Closed);
        assert_eq!(s.idle, crate::state::IdleFrame::from_index(9));
    }

    #[test]
    fn hide_stops_speech_and_expression_is_independent() {
        let mut c = Conductor::new(Timing::default());
        c.command(Command::Show, 0).unwrap();
        c.start_speech(track(), 300, 0).unwrap();
        c.command(Command::SetExpression(Expression::Smile), 10)
            .unwrap();
        assert_eq!(c.tick(20).unwrap().expression, Expression::Smile);
        c.command(Command::Hide, 30).unwrap();
        assert!(!c.is_speaking());
        assert_eq!(c.tick(40).unwrap().mouth, MouthShape::Closed);
    }

    #[test]
    fn new_speech_replaces_old() {
        let mut c = Conductor::new(Timing::default());
        c.command(Command::Show, 0).unwrap();
        c.start_speech(track(), 300, 0).unwrap();
        let other = LipTrack::build(
            &[LipEvent {
                at_ms: 0,
                cue: Cue::Vowel(Vowel::O),
            }],
            LipSyncConfig::default(),
        )
        .unwrap();
        c.start_speech(other, 100, 150).unwrap();
        assert_eq!(c.tick(160).unwrap().mouth, MouthShape::O);
    }

    #[test]
    fn extend_speech_keeps_talking_until_length_known() {
        let mut c = Conductor::new(Timing::default());
        c.command(Command::Show, 0).unwrap();
        c.start_speech(track(), 50, 0).unwrap();
        assert!(c.extend_speech(track(), None));
        // 長さが未定のあいだは、位置が止まっても話は続く
        assert_eq!(c.tick_at_position(500, 120).unwrap().mouth, MouthShape::I);
        assert!(c.is_speaking());
        c.extend_speech(track(), Some(300));
        c.tick_at_position(600, 300).unwrap();
        assert!(!c.is_speaking());
        assert!(!c.extend_speech(track(), None));
    }
}
