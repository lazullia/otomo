//! DC-ADR-7 の境界: 「表情の指定」「口の動き」「待機の動き」の 3 つを trait に分ける。
//! 表示の部品（今は無い。Mac 側で後から差し替える）はこの 3 つを実装する。
//!
//! 状態 1（表示）と状態 5（まばたき）に当たる語は境界に無い（T2 の成果物の 6 行・30 行）。
//! 境界に足すかは別の判断なので、ここでは `OutsideBoundary` として分けて置くだけにしている。

use crate::state::{Blink, DisplayState, Expression, IdleFrame, MouthShape};

/// 境界の語「表情の指定」。
pub trait ExpressionSpec {
    fn set_expression(&mut self, expression: Expression);
}

/// 境界の語「口の動き」。
pub trait MouthMovement {
    fn set_mouth(&mut self, mouth: MouthShape);
}

/// 境界の語「待機の動き」。
pub trait IdleMovement {
    fn set_idle_frame(&mut self, frame: IdleFrame);
}

/// 境界の 3 語に無い部分（状態 1・5）。
pub trait OutsideBoundary {
    fn set_visible(&mut self, visible: bool);
    fn set_blink(&mut self, blink: Blink);
}

/// 表示の面（窓と描画）。上の 4 つをまとめたもの。
pub trait DisplaySurface: ExpressionSpec + MouthMovement + IdleMovement + OutsideBoundary {}

impl<T: ExpressionSpec + MouthMovement + IdleMovement + OutsideBoundary> DisplaySurface for T {}

/// 前の状態と次の状態の差だけを表示の面へ渡す。返り値は渡した呼び出しの数。
pub fn push_diff<S: DisplaySurface + ?Sized>(
    prev: &DisplayState,
    next: &DisplayState,
    surface: &mut S,
) -> usize {
    let mut n = 0;
    if prev.visible != next.visible {
        surface.set_visible(next.visible);
        n += 1;
    }
    if prev.expression != next.expression {
        surface.set_expression(next.expression);
        n += 1;
    }
    if prev.mouth != next.mouth {
        surface.set_mouth(next.mouth);
        n += 1;
    }
    if prev.idle != next.idle {
        surface.set_idle_frame(next.idle);
        n += 1;
    }
    if prev.blink != next.blink {
        surface.set_blink(next.blink);
        n += 1;
    }
    n
}

/// 表示の面に渡された呼び出しの記録。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceCall {
    Visible(bool),
    Expression(Expression),
    Mouth(MouthShape),
    Idle(IdleFrame),
    Blink(Blink),
}

/// テスト用の偽の表示の面。呼ばれた順に記録するだけで、何も描かない。
#[derive(Debug, Default, Clone)]
pub struct RecordingSurface {
    pub calls: Vec<SurfaceCall>,
}

impl ExpressionSpec for RecordingSurface {
    fn set_expression(&mut self, expression: Expression) {
        self.calls.push(SurfaceCall::Expression(expression));
    }
}

impl MouthMovement for RecordingSurface {
    fn set_mouth(&mut self, mouth: MouthShape) {
        self.calls.push(SurfaceCall::Mouth(mouth));
    }
}

impl IdleMovement for RecordingSurface {
    fn set_idle_frame(&mut self, frame: IdleFrame) {
        self.calls.push(SurfaceCall::Idle(frame));
    }
}

impl OutsideBoundary for RecordingSurface {
    fn set_visible(&mut self, visible: bool) {
        self.calls.push(SurfaceCall::Visible(visible));
    }
    fn set_blink(&mut self, blink: Blink) {
        self.calls.push(SurfaceCall::Blink(blink));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_diff_no_calls() {
        let s = DisplayState::default();
        let mut r = RecordingSurface::default();
        assert_eq!(push_diff(&s, &s, &mut r), 0);
        assert!(r.calls.is_empty());
    }

    #[test]
    fn diff_is_pushed_in_fixed_order() {
        let prev = DisplayState::default();
        let next = DisplayState {
            visible: true,
            mouth: MouthShape::A,
            expression: Expression::Smile,
            idle: IdleFrame::F2,
            blink: Blink::Closed,
        };
        let mut r = RecordingSurface::default();
        assert_eq!(push_diff(&prev, &next, &mut r), 5);
        assert_eq!(
            r.calls,
            vec![
                SurfaceCall::Visible(true),
                SurfaceCall::Expression(Expression::Smile),
                SurfaceCall::Mouth(MouthShape::A),
                SurfaceCall::Idle(IdleFrame::F2),
                SurfaceCall::Blink(Blink::Closed),
            ]
        );
    }

    #[test]
    fn works_through_trait_object() {
        let prev = DisplayState::default();
        let next = DisplayState {
            mouth: MouthShape::O,
            ..prev
        };
        let mut r = RecordingSurface::default();
        {
            let dynsurf: &mut dyn DisplaySurface = &mut r;
            push_diff(&prev, &next, dynsurf);
        }
        assert_eq!(r.calls, vec![SurfaceCall::Mouth(MouthShape::O)]);
    }
}
