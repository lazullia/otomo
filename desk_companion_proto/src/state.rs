//! mock-window-r1.html の 5 状態を表す型。名前はすべて仮置き（mock と同じ）。

/// 状態 2「口の動き」: 閉じる / 開く / あ / い / う / え / お。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MouthShape {
    #[default]
    Closed,
    Open,
    A,
    I,
    U,
    E,
    O,
}

impl MouthShape {
    pub const ALL: [MouthShape; 7] = [
        MouthShape::Closed,
        MouthShape::Open,
        MouthShape::A,
        MouthShape::I,
        MouthShape::U,
        MouthShape::E,
        MouthShape::O,
    ];

    /// mock の figcaption と同じ表記。
    pub fn label(self) -> &'static str {
        match self {
            MouthShape::Closed => "閉じる",
            MouthShape::Open => "開く",
            MouthShape::A => "あ",
            MouthShape::I => "い",
            MouthShape::U => "う",
            MouthShape::E => "え",
            MouthShape::O => "お",
        }
    }

    pub fn is_closed(self) -> bool {
        self == MouthShape::Closed
    }
}

/// 母音（口の形のうち あ〜お に当たるもの）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Vowel {
    A,
    I,
    U,
    E,
    O,
}

impl From<Vowel> for MouthShape {
    fn from(v: Vowel) -> Self {
        match v {
            Vowel::A => MouthShape::A,
            Vowel::I => MouthShape::I,
            Vowel::U => MouthShape::U,
            Vowel::E => MouthShape::E,
            Vowel::O => MouthShape::O,
        }
    }
}

/// 状態 3「表情の切り替え」。種類と名前は mock と同じ仮置き。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Expression {
    #[default]
    Neutral,
    Smile,
    Troubled,
}

impl Expression {
    pub const ALL: [Expression; 3] = [Expression::Neutral, Expression::Smile, Expression::Troubled];

    pub fn label(self) -> &'static str {
        match self {
            Expression::Neutral => "通常",
            Expression::Smile => "にこにこ",
            Expression::Troubled => "困った",
        }
    }
}

/// 状態 4「待機」の 3 コマ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum IdleFrame {
    #[default]
    F1,
    F2,
    F3,
}

impl IdleFrame {
    pub const ALL: [IdleFrame; 3] = [IdleFrame::F1, IdleFrame::F2, IdleFrame::F3];

    /// 1 → 2 → 3 → 1 の順。
    pub fn next(self) -> IdleFrame {
        match self {
            IdleFrame::F1 => IdleFrame::F2,
            IdleFrame::F2 => IdleFrame::F3,
            IdleFrame::F3 => IdleFrame::F1,
        }
    }

    /// 0 始まりの番号から（3 で割った余り）。
    pub fn from_index(i: u64) -> IdleFrame {
        match i % 3 {
            0 => IdleFrame::F1,
            1 => IdleFrame::F2,
            _ => IdleFrame::F3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            IdleFrame::F1 => "コマ 1",
            IdleFrame::F2 => "コマ 2",
            IdleFrame::F3 => "コマ 3",
        }
    }
}

/// 状態 5「まばたき」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Blink {
    #[default]
    Open,
    Closed,
}

impl Blink {
    pub fn label(self) -> &'static str {
        match self {
            Blink::Open => "開く",
            Blink::Closed => "閉じる",
        }
    }
}

/// 状態 1「表示（全体）」を含む、ある時点の見た目の全体。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DisplayState {
    /// 窓の中にキャラの全体を出しているか（状態 1）。
    pub visible: bool,
    pub mouth: MouthShape,
    pub expression: Expression,
    pub idle: IdleFrame,
    pub blink: Blink,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_next_cycles_through_three_frames() {
        let mut f = IdleFrame::F1;
        let mut seen = vec![f];
        for _ in 0..6 {
            f = f.next();
            seen.push(f);
        }
        use IdleFrame::*;
        assert_eq!(seen, vec![F1, F2, F3, F1, F2, F3, F1]);
    }

    #[test]
    fn idle_from_index_wraps() {
        assert_eq!(IdleFrame::from_index(0), IdleFrame::F1);
        assert_eq!(IdleFrame::from_index(4), IdleFrame::F2);
        assert_eq!(
            IdleFrame::from_index(u64::MAX),
            IdleFrame::from_index(u64::MAX % 3)
        );
    }

    #[test]
    fn labels_match_mock_captions() {
        let mouths: Vec<_> = MouthShape::ALL.iter().map(|m| m.label()).collect();
        assert_eq!(mouths, ["閉じる", "開く", "あ", "い", "う", "え", "お"]);
        let exprs: Vec<_> = Expression::ALL.iter().map(|e| e.label()).collect();
        assert_eq!(exprs, ["通常", "にこにこ", "困った"]);
        assert_eq!(Blink::Open.label(), "開く");
        assert_eq!(Blink::Closed.label(), "閉じる");
    }

    #[test]
    fn vowel_maps_to_mouth() {
        assert_eq!(MouthShape::from(Vowel::A), MouthShape::A);
        assert_eq!(MouthShape::from(Vowel::O), MouthShape::O);
    }

    #[test]
    fn default_state_is_hidden_neutral_closed() {
        let s = DisplayState::default();
        assert!(!s.visible);
        assert_eq!(s.mouth, MouthShape::Closed);
        assert_eq!(s.expression, Expression::Neutral);
        assert_eq!(s.idle, IdleFrame::F1);
        assert_eq!(s.blink, Blink::Open);
    }
}
