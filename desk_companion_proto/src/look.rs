//! キャラクターの見た目・感情・仕草・タイマー表示に関する純粋な型（Live2D / 描画層に依存しない）。

use crate::state::Expression;

/// 返事・聞き取りから決める感情。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Emotion {
    /// 穏やか
    #[default]
    Calm,
    Happy,
    /// 照れ
    Shy,
    /// 悲しい
    Sad,
    /// 困った
    Troubled,
    /// 驚き
    Surprised,
    /// 眠い
    Sleepy,
}

impl Emotion {
    pub fn label(self) -> &'static str {
        match self {
            Emotion::Calm => "穏やか",
            Emotion::Happy => "嬉しい",
            Emotion::Shy => "照れ",
            Emotion::Sad => "悲しい",
            Emotion::Troubled => "困った",
            Emotion::Surprised => "驚き",
            Emotion::Sleepy => "眠い",
        }
    }

    /// 状態の表情（3 つ）への対応。
    pub fn expression(self) -> Expression {
        match self {
            Emotion::Calm | Emotion::Surprised | Emotion::Sleepy => Expression::Neutral,
            Emotion::Happy | Emotion::Shy => Expression::Smile,
            Emotion::Sad | Emotion::Troubled => Expression::Troubled,
        }
    }
}

/// 目の切り替え（照れ・困ったなどの短い演出）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EyeFlash {
    /// ぐるぐる目
    Dizzy,
    /// ハート目
    Heart,
    /// ＞＜の目
    Squint,
}

impl EyeFlash {
    pub fn id(self) -> &'static str {
        match self {
            EyeFlash::Dizzy => "key3",
            EyeFlash::Heart => "key4",
            EyeFlash::Squint => "key5",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            EyeFlash::Dizzy => "ぐるぐる目",
            EyeFlash::Heart => "ハート目",
            EyeFlash::Squint => "＞＜の目",
        }
    }
}

/// 手の形の仕草。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hand {
    #[default]
    Rest,
    /// 人差し指を立てる（説明）
    Finger,
    /// 胸に手を当てる
    Chest,
    /// 猫じゃらし
    Foxtail,
}

impl Hand {
    pub fn label(self) -> &'static str {
        match self {
            Hand::Rest => "下ろす",
            Hand::Finger => "人差し指",
            Hand::Chest => "胸に手",
            Hand::Foxtail => "猫じゃらし",
        }
    }
}

/// 話し始め・眠いときの短い反応の種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReactionKind {
    Bounce,
    Fluster,
    NodOff,
}

impl ReactionKind {
    pub const ALL: [ReactionKind; 3] = [
        ReactionKind::Bounce,
        ReactionKind::Fluster,
        ReactionKind::NodOff,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ReactionKind::Bounce => "弾む",
            ReactionKind::Fluster => "あわてる",
            ReactionKind::NodOff => "こっくり",
        }
    }

    pub fn for_emotion(e: Emotion) -> Option<Self> {
        match e {
            Emotion::Happy => Some(ReactionKind::Bounce),
            Emotion::Troubled => Some(ReactionKind::Fluster),
            Emotion::Sleepy => Some(ReactionKind::NodOff),
            _ => None,
        }
    }
}

/// ポモドーロ・声のタイマー表示の段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerKind {
    Work,
    Break,
    LongBreak,
    Timer,
}

impl TimerKind {
    pub fn color(self) -> u32 {
        match self {
            TimerKind::Work => 0x00E8_5A47,
            TimerKind::Break => 0x0040_C070,
            TimerKind::LongBreak => 0x0050_90E0,
            TimerKind::Timer => 0x00E0_A030,
        }
    }
}

/// ポモドーロ・タイマーを画面に出すための値。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimerView {
    pub kind: TimerKind,
    /// 今の段の残りの割合（1 = 始まったところ、0 = 終わり）
    pub left: f32,
    /// 今の段の残り（秒）
    pub secs_left: u32,
    /// 今の段が始まってからの秒
    pub secs_in: u32,
    /// 今の組の何回目か・長い休憩までの回数
    pub round: u32,
    pub cycles: u32,
}

/// 描く範囲の選び方。`Full` はモデル全体、`Upper(r)` は上から割合 r の部分。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Framing {
    Full,
    Upper(f32),
}

/// 休憩・うとうと・居眠り・寝起きなどのくつろぎ状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LunaRestState {
    #[default]
    Awake,
    Resting,
    Dozing,
    Sleeping,
    WakingUp,
    Busted,
}

impl LunaRestState {
    pub fn label(self) -> &'static str {
        match self {
            LunaRestState::Awake => "起きている",
            LunaRestState::Resting => "休憩",
            LunaRestState::Dozing => "うとうと",
            LunaRestState::Sleeping => "居眠り",
            LunaRestState::WakingUp => "寝起き",
            LunaRestState::Busted => "見られた（照れ）",
        }
    }

    pub fn is_sleeping_like(self) -> bool {
        matches!(self, LunaRestState::Dozing | LunaRestState::Sleeping)
    }
}
