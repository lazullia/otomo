//! 5 状態の切り替えの部分。純粋で、同じコマンドと時刻の並びからは同じ状態の並びを作る。
//! 時刻はミリ秒の数で外から渡す（`clock` を参照）。乱数は使わない。

use crate::state::{Blink, DisplayState, Expression, IdleFrame, MouthShape};

/// 待機のコマ送りとまばたきの間隔（値は仮置き。合格の基準は未確認: BP9）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    idle_frame_ms: u64,
    blink_interval_ms: u64,
    blink_closed_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingError {
    /// 待機の 1 コマの長さが 0。
    ZeroIdleFrame,
    /// 目を閉じている長さが 0。
    ZeroBlinkClosed,
    /// 目を閉じている長さが間隔以上（ずっと閉じたままになる）。
    BlinkClosedNotShorterThanInterval,
}

impl Timing {
    pub fn new(
        idle_frame_ms: u64,
        blink_interval_ms: u64,
        blink_closed_ms: u64,
    ) -> Result<Self, TimingError> {
        if idle_frame_ms == 0 {
            return Err(TimingError::ZeroIdleFrame);
        }
        if blink_closed_ms == 0 {
            return Err(TimingError::ZeroBlinkClosed);
        }
        if blink_closed_ms >= blink_interval_ms {
            return Err(TimingError::BlinkClosedNotShorterThanInterval);
        }
        Ok(Self {
            idle_frame_ms,
            blink_interval_ms,
            blink_closed_ms,
        })
    }

    pub fn idle_frame_ms(&self) -> u64 {
        self.idle_frame_ms
    }
    pub fn blink_interval_ms(&self) -> u64 {
        self.blink_interval_ms
    }
    pub fn blink_closed_ms(&self) -> u64 {
        self.blink_closed_ms
    }

    /// 表示を始めてからの経過で待機のコマを出す。
    pub fn idle_at(&self, elapsed_ms: u64) -> IdleFrame {
        IdleFrame::from_index(elapsed_ms / self.idle_frame_ms)
    }

    /// 表示を始めてからの経過でまばたきを出す。各間隔の最後の `blink_closed_ms` だけ閉じる。
    pub fn blink_at(&self, elapsed_ms: u64) -> Blink {
        let phase = elapsed_ms % self.blink_interval_ms;
        if phase >= self.blink_interval_ms - self.blink_closed_ms {
            Blink::Closed
        } else {
            Blink::Open
        }
    }
}

impl Default for Timing {
    /// 仮置きの値: 待機 1 コマ 500ms、まばたき 4000ms ごとに 150ms 閉じる。
    fn default() -> Self {
        Self {
            idle_frame_ms: 500,
            blink_interval_ms: 4000,
            blink_closed_ms: 150,
        }
    }
}

/// 外から渡す切り替えの指示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// 状態 1: 表示する（すでに表示中なら何もしない）。
    Show,
    /// 表示をやめる。口は閉じ、待機とまばたきは初めに戻る。表情は残す。
    Hide,
    /// 状態 3: 表情の指定。表示していなくても受け付ける（次に表示したときに使う）。
    SetExpression(Expression),
    /// 状態 2: 口の動き。表示していないときは受け付けない。
    SetMouth(MouthShape),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineError {
    /// 前に受け取った時刻より前の時刻が来た。
    TimeWentBackwards { last_ms: u64, now_ms: u64 },
    /// 表示していないのに口の動きが来た。
    NotVisible,
}

/// 切り替えの部分。
#[derive(Debug, Clone)]
pub struct Machine {
    timing: Timing,
    state: DisplayState,
    shown_at_ms: Option<u64>,
    last_ms: u64,
    blink_offset_ms: u64,
}

impl Machine {
    pub fn new(timing: Timing) -> Self {
        Self {
            timing,
            state: DisplayState::default(),
            shown_at_ms: None,
            last_ms: 0,
            blink_offset_ms: 0,
        }
    }

    pub fn state(&self) -> DisplayState {
        self.state
    }

    pub fn timing(&self) -> Timing {
        self.timing
    }

    /// r156: まばたきの間隔を変える（待機中の眠い表現など）。閉じる時間より長いときだけ変え、切り替え時に急に閉じないように周期を揃える。
    pub fn set_blink_interval_ms(&mut self, interval_ms: u64) {
        if interval_ms <= self.timing.blink_closed_ms || interval_ms == self.timing.blink_interval_ms {
            return;
        }
        if let Some(start) = self.shown_at_ms {
            let elapsed = self.last_ms.saturating_sub(start);
            let rem = elapsed % interval_ms;
            self.blink_offset_ms = if rem == 0 { 0 } else { interval_ms - rem };
        } else {
            self.blink_offset_ms = 0;
        }
        self.timing.blink_interval_ms = interval_ms;
    }

    /// 時刻だけを進め、待機のコマとまばたきを更新する。
    pub fn update(&mut self, now_ms: u64) -> Result<DisplayState, MachineError> {
        if now_ms < self.last_ms {
            return Err(MachineError::TimeWentBackwards {
                last_ms: self.last_ms,
                now_ms,
            });
        }
        self.last_ms = now_ms;
        match self.shown_at_ms {
            Some(start) => {
                let elapsed = now_ms - start;
                self.state.idle = self.timing.idle_at(elapsed);
                self.state.blink = self
                    .timing
                    .blink_at(elapsed.saturating_add(self.blink_offset_ms));
            }
            None => {
                self.state.idle = IdleFrame::F1;
                self.state.blink = Blink::Open;
            }
        }
        Ok(self.state)
    }

    /// 時刻を進めてから指示を当てる。失敗したときは状態を変えない。
    pub fn apply(&mut self, cmd: Command, now_ms: u64) -> Result<DisplayState, MachineError> {
        if now_ms < self.last_ms {
            return Err(MachineError::TimeWentBackwards {
                last_ms: self.last_ms,
                now_ms,
            });
        }
        if matches!(cmd, Command::SetMouth(_)) && !self.state.visible {
            return Err(MachineError::NotVisible);
        }
        self.update(now_ms)?;
        match cmd {
            Command::Show => {
                if !self.state.visible {
                    self.state.visible = true;
                    self.shown_at_ms = Some(now_ms);
                    self.state.idle = IdleFrame::F1;
                    self.state.blink = Blink::Open;
                }
            }
            Command::Hide => {
                self.state.visible = false;
                self.shown_at_ms = None;
                self.state.mouth = MouthShape::Closed;
                self.state.idle = IdleFrame::F1;
                self.state.blink = Blink::Open;
            }
            Command::SetExpression(e) => self.state.expression = e,
            Command::SetMouth(m) => self.state.mouth = m,
        }
        Ok(self.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boundary::{push_diff, RecordingSurface, SurfaceCall};
    use crate::clock::{Clock, ManualClock};

    fn t() -> Timing {
        Timing::new(100, 1000, 100).unwrap()
    }

    #[test]
    fn timing_rejects_bad_values() {
        assert_eq!(Timing::new(0, 1000, 100), Err(TimingError::ZeroIdleFrame));
        assert_eq!(Timing::new(100, 1000, 0), Err(TimingError::ZeroBlinkClosed));
        assert_eq!(
            Timing::new(100, 100, 100),
            Err(TimingError::BlinkClosedNotShorterThanInterval)
        );
        assert_eq!(
            Timing::new(100, 0, 1),
            Err(TimingError::BlinkClosedNotShorterThanInterval)
        );
        assert!(Timing::new(1, 2, 1).is_ok());
    }

    #[test]
    fn default_timing_is_valid() {
        let d = Timing::default();
        assert_eq!(
            Timing::new(
                d.idle_frame_ms(),
                d.blink_interval_ms(),
                d.blink_closed_ms()
            ),
            Ok(d)
        );
    }

    #[test]
    fn starts_hidden_and_shows() {
        let mut m = Machine::new(t());
        assert!(!m.state().visible);
        let s = m.apply(Command::Show, 0).unwrap();
        assert!(s.visible);
        assert_eq!(s.idle, IdleFrame::F1);
        assert_eq!(s.blink, Blink::Open);
    }

    #[test]
    fn idle_cycles_by_tick_from_show_time() {
        let mut m = Machine::new(t());
        m.apply(Command::Show, 1_000).unwrap();
        let frames: Vec<_> = [1_000, 1_099, 1_100, 1_200, 1_300, 1_400, 1_550]
            .iter()
            .map(|&ms| m.update(ms).unwrap().idle)
            .collect();
        use IdleFrame::*;
        assert_eq!(frames, vec![F1, F1, F2, F3, F1, F2, F3]);
    }

    #[test]
    fn blink_closes_only_at_end_of_each_interval() {
        let mut m = Machine::new(t());
        m.apply(Command::Show, 0).unwrap();
        let at = |m: &mut Machine, ms| m.update(ms).unwrap().blink;
        assert_eq!(at(&mut m, 0), Blink::Open);
        assert_eq!(at(&mut m, 899), Blink::Open);
        assert_eq!(at(&mut m, 900), Blink::Closed); // 境界: ちょうど閉じ始め
        assert_eq!(at(&mut m, 999), Blink::Closed);
        assert_eq!(at(&mut m, 1000), Blink::Open); // 境界: 次の間隔の頭
        assert_eq!(at(&mut m, 1900), Blink::Closed);
    }

    #[test]
    fn blink_count_over_ten_seconds_with_manual_clock() {
        let mut m = Machine::new(t());
        let mut clock = ManualClock::new(0);
        m.apply(Command::Show, clock.now_ms()).unwrap();
        let mut closings = 0;
        let mut prev = m.state().blink;
        for _ in 0..10_000 {
            clock.advance(1);
            let b = m.update(clock.now_ms()).unwrap().blink;
            if prev == Blink::Open && b == Blink::Closed {
                closings += 1;
            }
            prev = b;
        }
        assert_eq!(closings, 10);
    }

    #[test]
    fn hidden_state_does_not_animate() {
        let mut m = Machine::new(t());
        let s = m.update(950).unwrap();
        assert_eq!(s.idle, IdleFrame::F1);
        assert_eq!(s.blink, Blink::Open);
        assert!(!s.visible);
    }

    #[test]
    fn mouth_rejected_when_hidden_and_state_unchanged() {
        let mut m = Machine::new(t());
        let before = m.state();
        assert_eq!(
            m.apply(Command::SetMouth(MouthShape::A), 10),
            Err(MachineError::NotVisible)
        );
        assert_eq!(m.state(), before);
    }

    #[test]
    fn every_mouth_shape_can_be_set_and_reset() {
        let mut m = Machine::new(t());
        m.apply(Command::Show, 0).unwrap();
        for (i, shape) in MouthShape::ALL.iter().enumerate() {
            let s = m.apply(Command::SetMouth(*shape), i as u64).unwrap();
            assert_eq!(s.mouth, *shape);
        }
        let s = m.apply(Command::SetMouth(MouthShape::Closed), 50).unwrap();
        assert!(s.mouth.is_closed());
    }

    #[test]
    fn expression_kept_across_hide_and_settable_while_hidden() {
        let mut m = Machine::new(t());
        m.apply(Command::SetExpression(Expression::Troubled), 0)
            .unwrap();
        m.apply(Command::Show, 0).unwrap();
        m.apply(Command::SetMouth(MouthShape::O), 10).unwrap();
        let s = m.apply(Command::Hide, 20).unwrap();
        assert_eq!(s.expression, Expression::Troubled);
        assert_eq!(s.mouth, MouthShape::Closed);
        assert!(!s.visible);
    }

    #[test]
    fn show_twice_does_not_restart_animation() {
        let mut m = Machine::new(t());
        m.apply(Command::Show, 0).unwrap();
        let s = m.apply(Command::Show, 150).unwrap();
        assert_eq!(s.idle, IdleFrame::F2);
    }

    #[test]
    fn show_after_hide_restarts_from_frame_one() {
        let mut m = Machine::new(t());
        m.apply(Command::Show, 0).unwrap();
        m.update(250).unwrap();
        m.apply(Command::Hide, 260).unwrap();
        let s = m.apply(Command::Show, 1_000).unwrap();
        assert_eq!(s.idle, IdleFrame::F1);
        assert_eq!(m.update(1_100).unwrap().idle, IdleFrame::F2);
    }

    #[test]
    fn time_going_backwards_is_an_error_and_changes_nothing() {
        let mut m = Machine::new(t());
        m.apply(Command::Show, 500).unwrap();
        let before = m.state();
        assert_eq!(
            m.update(499),
            Err(MachineError::TimeWentBackwards {
                last_ms: 500,
                now_ms: 499
            })
        );
        assert_eq!(
            m.apply(Command::SetExpression(Expression::Smile), 10),
            Err(MachineError::TimeWentBackwards {
                last_ms: 500,
                now_ms: 10
            })
        );
        assert_eq!(m.state(), before);
        assert!(m.update(500).is_ok()); // 同じ時刻はよい
    }

    #[test]
    fn large_time_values_do_not_overflow() {
        let mut m = Machine::new(Timing::default());
        m.apply(Command::Show, u64::MAX - 10).unwrap();
        let s = m.update(u64::MAX).unwrap();
        assert!(s.visible);
    }

    #[test]
    fn same_inputs_give_same_outputs() {
        let script = [
            (Command::Show, 0),
            (Command::SetExpression(Expression::Smile), 120),
            (Command::SetMouth(MouthShape::A), 340),
            (Command::SetMouth(MouthShape::Closed), 905),
            (Command::Hide, 2_000),
        ];
        let run = || {
            let mut m = Machine::new(t());
            script
                .iter()
                .map(|(c, ms)| m.apply(*c, *ms).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn machine_drives_surface_through_boundary() {
        let mut m = Machine::new(t());
        let mut surface = RecordingSurface::default();
        let mut prev = m.state();
        let steps: [(Option<Command>, u64); 4] = [
            (Some(Command::Show), 0),
            (Some(Command::SetExpression(Expression::Smile)), 50),
            (None, 100),
            (Some(Command::SetMouth(MouthShape::I)), 120),
        ];
        for (cmd, ms) in steps {
            let next = match cmd {
                Some(c) => m.apply(c, ms).unwrap(),
                None => m.update(ms).unwrap(),
            };
            push_diff(&prev, &next, &mut surface);
            prev = next;
        }
        assert_eq!(
            surface.calls,
            vec![
                SurfaceCall::Visible(true),
                SurfaceCall::Expression(Expression::Smile),
                SurfaceCall::Idle(IdleFrame::F2),
                SurfaceCall::Mouth(MouthShape::I),
            ]
        );
    }

    #[test]
    fn set_blink_interval_slows_blink_without_sudden_close() {
        let mut m = Machine::new(Timing::new(500, 1000, 100).unwrap());
        m.apply(Command::Show, 0).unwrap();
        m.update(850).unwrap();
        m.set_blink_interval_ms(2000);
        // 切り替え直後は開いたまま、2000 ms 周期になる
        assert_eq!(m.update(851).unwrap().blink, Blink::Open);
        let mut closings = 0;
        let mut prev = Blink::Open;
        for ms in 852..=4852 {
            let b = m.update(ms).unwrap().blink;
            if prev == Blink::Open && b == Blink::Closed {
                closings += 1;
            }
            prev = b;
        }
        assert_eq!(closings, 2);
    }
}
