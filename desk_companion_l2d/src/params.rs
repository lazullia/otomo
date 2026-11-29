//! proto の表示の状態（DC-ADR-7 の境界の 3 語＋表示・まばたき）を、モデルのパラメータの値に写す。
//! ID は添付のモデルの設定のファイル（model3.json の EyeBlink、cdi3.json、vtube.json の対応）から選んだ仮置き。

use desk_companion_proto::state::{Blink, DisplayState, Expression, MouthShape};

/// 口に使う ID（vtube.json で MouthOpen → ParamMouthOpenY、VoiceA〜O → ParamA〜ParamO）。
pub const MOUTH_OPEN: &str = "ParamMouthOpenY";
pub const VOWELS: [&str; 5] = ["ParamA", "ParamI", "ParamU", "ParamE", "ParamO"];
/// まばたき（model3.json の Groups の EyeBlink）。
pub const EYES: [&str; 2] = ["ParamEyeLOpen", "ParamEyeROpen"];
/// 表情に使う ID。にこにこ＝EyeSmile と ParamMouthForm。困った＝流冷汗.exp3.json が動かす key13（汗）と ParamMouthForm を下げる。
pub const EYE_SMILE: &str = "EyeSmile";
pub const MOUTH_FORM: &str = "ParamMouthForm";
pub const SWEAT: &str = "key13";
/// r7: key13 だけでは描く部品が 1 つも変わらない（公式 Core でも同じ。他の 508 の ID を 1 つずつ最小・最大にして調べると、
/// SweatBurst2「冒汗1 开关」か SweatBurst4「冒汗2 开关」が 1 のときだけ汗の 3 部品の不透明度が変わる）。困ったでは SweatBurst2 も 1 にする（仮置き）。
pub const SWEAT_SWITCH: &str = "SweatBurst2";
/// r5 の「豊かな」表情で足す ID: 脸红.exp3.json の key7（頬の赤み）と、眉の上下（cdi3.json の ParamBrowLY・ParamBrowRY）。
pub const BLUSH: &str = "key7";
pub const BROWS: [&str; 2] = ["ParamBrowLY", "ParamBrowRY"];
/// r156: 目を細める（`LEyeSquint`・`REyeSquint`、0〜1）
pub const EYE_SQUINTS: [&str; 2] = ["LEyeSquint", "REyeSquint"];
/// r6: 口の形（cdi3.json の MouthFunnel「漏斗嘴」）。ParamA〜ParamO は 1 にしても描く部品が 1 つも変わらない（r7 で公式 Core でも同じと確かめた。
/// どの形にも結び付いていない）ため、
/// Rich では母音ごとに ParamMouthForm（横に広げる・すぼめる）と MouthFunnel（とがらせる）も動かす（値は仮置き）。
pub const MOUTH_FUNNEL: &str = "MouthFunnel";
/// r8: cdi3.json の Mouthpucker「撅嘴」（BlendShape の種類）。公式 Core で効く（r7）。口が閉じ気味（ParamMouthOpenY が 0.35 以下）のとき 9 部品が動き、
/// 0.5 以上では 1 部品だけ（core_dump で確かめた）。
pub const MOUTH_PUCKER: &str = "Mouthpucker";
/// r8: cdi3.json の MouthX（BlendShape の種類、−1〜1）。公式 Core で効く。箱の PNG では口が左右にずれて片側が上がる形に見えた（作業者の見方）。
pub const MOUTH_X: &str = "MouthX";

/// 母音ごとの口の形の足し分。Rich だけ。値はどれも仮置き。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VowelShape {
    /// ParamMouthForm に足す値
    pub form: f32,
    pub funnel: f32,
    pub pucker: f32,
    pub mouth_x: f32,
}

/// 母音ごとの口の形（仮置き）。r6: い・え は横に広げ、う・お は ParamMouthForm を下げて MouthFunnel でとがらせる。
/// r8: う・お に Mouthpucker（う 1.0、お 0.6）を足した。MouthX は左右にずれる形なので、どの母音も 0（仮置き。使うならオーナーの判断）。
pub fn vowel_shape(m: MouthShape) -> VowelShape {
    let (form, funnel, pucker) = match m {
        MouthShape::I => (0.6, 0.0, 0.0),
        MouthShape::E => (0.3, 0.0, 0.0),
        MouthShape::U => (-0.3, 0.8, 1.0),
        MouthShape::O => (-0.2, 0.5, 0.6),
        _ => (0.0, 0.0, 0.0),
    };
    VowelShape {
        form,
        funnel,
        pucker,
        mouth_x: 0.0,
    }
}

/// 表情の写し方の組（r5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    /// r4 と同じ（にこにこ＝EyeSmile・ParamMouthForm、困った＝汗 key13・口を下げる）
    #[default]
    Basic,
    /// Basic に、にこにこで眉を上げる、困ったで眉を下げるを足す（r17: 頬の赤み（key7）はにこにこから外し、感情の「照れ」だけに。`emotion`）
    Rich,
}

/// 1 コマ分のパラメータの指定（ID と、モデルの範囲のままの値）。
/// 添付のモデルで読んだ範囲: 口と母音と key13 は 0〜1、目は 0〜1.5（既定 1）、EyeSmile と ParamMouthForm は −1〜1（既定 0）。
#[derive(Debug, Clone, PartialEq)]
pub struct ParamSet {
    pub values: Vec<(&'static str, f32)>,
}

/// 表示の状態からパラメータの指定を作る。
/// 口の開きと母音、目の開き、表情の 3 つを毎コマ必ず指定する（モデルの待機の動きより後に当てて上書きする）。
pub fn from_state(s: &DisplayState) -> ParamSet {
    from_state_with(s, Profile::Basic)
}

/// 表情の写し方の組を選んで作る。
pub fn from_state_with(s: &DisplayState, profile: Profile) -> ParamSet {
    let mut v: Vec<(&'static str, f32)> = Vec::new();
    let (open, vowel): (f32, Option<usize>) = match s.mouth {
        MouthShape::Closed => (0.0, None),
        MouthShape::Open => (0.5, None),
        MouthShape::A => (1.0, Some(0)),
        MouthShape::I => (0.35, Some(1)),
        MouthShape::U => (0.35, Some(2)),
        MouthShape::E => (0.6, Some(3)),
        MouthShape::O => (0.75, Some(4)),
    };
    v.push((MOUTH_OPEN, open));
    for (i, id) in VOWELS.iter().enumerate() {
        v.push((id, if vowel == Some(i) { 1.0 } else { 0.0 }));
    }
    let eye = if s.blink == Blink::Closed { 0.0 } else { 1.0 };
    for id in EYES {
        v.push((id, eye));
    }
    let (smile, form, sweat) = match s.expression {
        Expression::Neutral => (0.0, 0.0, 0.0),
        Expression::Smile => (1.0, 1.0, 0.0),
        Expression::Troubled => (0.0, -0.6, 1.0),
    };
    v.push((EYE_SMILE, smile));
    let (form, shape) = if profile == Profile::Rich {
        let vs = vowel_shape(s.mouth);
        ((form + vs.form).clamp(-1.0, 1.0), vs)
    } else {
        (form, VowelShape::default())
    };
    v.push((MOUTH_FORM, form));
    if profile == Profile::Rich {
        v.push((MOUTH_FUNNEL, shape.funnel));
        v.push((MOUTH_PUCKER, shape.pucker));
        v.push((MOUTH_X, shape.mouth_x));
    }
    v.push((SWEAT, sweat));
    v.push((SWEAT_SWITCH, sweat));
    if profile == Profile::Rich {
        let (blush, brow) = match s.expression {
            Expression::Neutral => (0.0, 0.0),
            Expression::Smile => (0.0, 0.4),
            Expression::Troubled => (0.0, -0.7),
        };
        v.push((BLUSH, blush));
        for id in BROWS {
            v.push((id, brow));
        }
    }
    ParamSet { values: v }
}

/// 使う ID の一覧（モデルに有るかを起動のときに確かめる）。
pub fn all_ids() -> Vec<&'static str> {
    let mut v = vec![MOUTH_OPEN];
    v.extend(VOWELS);
    v.extend(EYES);
    v.extend([
        EYE_SMILE,
        MOUTH_FORM,
        SWEAT,
        SWEAT_SWITCH,
        BLUSH,
        MOUTH_FUNNEL,
        MOUTH_PUCKER,
        MOUTH_X,
    ]);
    v.extend(BROWS);
    v
}

/// 値を急に変えず、目標へ近づける（r5。口の動きの見た目のため）。
/// 近づく速さは ID ごと: 口と母音 40 ms、目 25 ms、表情 200 ms（時定数。仮置き）。
#[derive(Debug, Clone, Default)]
pub struct Smoother {
    cur: Vec<(&'static str, f32)>,
}

impl Smoother {
    pub fn tau(id: &str) -> f32 {
        if id == MOUTH_OPEN
            || id == MOUTH_FUNNEL
            || id == MOUTH_PUCKER
            || id == MOUTH_X
            || VOWELS.contains(&id)
        {
            0.04
        } else if id == MOUTH_FORM {
            // r6: 母音で口の形も変えるため、表情より速く（仮置き）
            0.06
        } else if EYES.contains(&id) {
            0.025
        } else {
            0.2
        }
    }

    /// dt 秒進めた値を返す。初めての ID は目標の値から始める。
    pub fn step(&mut self, target: &ParamSet, dt: f32) -> ParamSet {
        let mut out = Vec::with_capacity(target.values.len());
        for (id, t) in &target.values {
            let v = match self.cur.iter_mut().find(|(k, _)| k == id) {
                Some((_, c)) => {
                    let a = 1.0 - (-dt.max(0.0) / Self::tau(id)).exp();
                    *c += (t - *c) * a;
                    *c
                }
                None => {
                    self.cur.push((id, *t));
                    *t
                }
            };
            out.push((*id, v));
        }
        ParamSet { values: out }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(p: &ParamSet, id: &str) -> f32 {
        p.values.iter().find(|(k, _)| *k == id).unwrap().1
    }

    #[test]
    fn mouth_vowels() {
        let mut s = DisplayState {
            visible: true,
            ..DisplayState::default()
        };
        s.mouth = MouthShape::A;
        let p = from_state(&s);
        assert_eq!(get(&p, MOUTH_OPEN), 1.0);
        assert_eq!(get(&p, "ParamA"), 1.0);
        assert_eq!(get(&p, "ParamI"), 0.0);
        s.mouth = MouthShape::Closed;
        let p = from_state(&s);
        assert_eq!(get(&p, MOUTH_OPEN), 0.0);
        assert!(VOWELS.iter().all(|id| get(&p, id) == 0.0));
    }

    #[test]
    fn blink_and_expression() {
        let s = DisplayState {
            visible: true,
            blink: Blink::Closed,
            expression: Expression::Troubled,
            ..DisplayState::default()
        };
        let p = from_state(&s);
        assert_eq!(get(&p, "ParamEyeLOpen"), 0.0);
        assert_eq!(get(&p, SWEAT), 1.0);
        assert_eq!(get(&p, SWEAT_SWITCH), 1.0);
        let s2 = DisplayState {
            expression: Expression::Smile,
            ..s
        };
        assert_eq!(get(&from_state(&s2), EYE_SMILE), 1.0);
        assert_eq!(
            from_state_with(&s2, Profile::Rich).values.len(),
            all_ids().len()
        );
        // r17: にこにこでは頬を赤くしない（照れのときだけ。emotion）
        assert_eq!(get(&from_state_with(&s2, Profile::Rich), BLUSH), 0.0);
        assert!(from_state(&s2).values.iter().all(|(k, _)| *k != BLUSH));
    }

    #[test]
    fn smoother_approaches_target() {
        let mut sm = Smoother::default();
        let closed = DisplayState {
            visible: true,
            ..DisplayState::default()
        };
        let open = DisplayState {
            mouth: MouthShape::A,
            ..closed
        };
        assert_eq!(get(&sm.step(&from_state(&closed), 0.016), MOUTH_OPEN), 0.0);
        let a = get(&sm.step(&from_state(&open), 0.016), MOUTH_OPEN);
        assert!(a > 0.2 && a < 0.5, "{a}");
        let mut b = a;
        for _ in 0..20 {
            b = get(&sm.step(&from_state(&open), 0.016), MOUTH_OPEN);
        }
        assert!(b > 0.99);
        // 表情はゆっくり
        let sm2 = &mut Smoother::default();
        sm2.step(&from_state(&closed), 0.016);
        let smile = DisplayState {
            expression: Expression::Smile,
            ..closed
        };
        assert!(get(&sm2.step(&from_state(&smile), 0.016), EYE_SMILE) < 0.1);
    }

    #[test]
    fn rich_moves_mouth_form_and_funnel_by_vowel() {
        use desk_companion_proto::state::DisplayState;
        let mut st = DisplayState {
            mouth: MouthShape::U,
            ..DisplayState::default()
        };
        let p = from_state_with(&st, Profile::Rich);
        assert_eq!(get(&p, MOUTH_FUNNEL), 0.8);
        assert_eq!(get(&p, MOUTH_PUCKER), 1.0);
        assert_eq!(get(&p, MOUTH_X), 0.0);
        assert!((get(&p, MOUTH_FORM) + 0.3).abs() < 1e-6);
        st.mouth = MouthShape::I;
        st.expression = Expression::Smile;
        let p = from_state_with(&st, Profile::Rich);
        assert_eq!(get(&p, MOUTH_FORM), 1.0); // にこにこ 1.0 ＋ い 0.6 は 1.0 で頭打ち
        let b = from_state_with(&st, Profile::Basic);
        assert!(b
            .values
            .iter()
            .all(|(k, _)| *k != MOUTH_FUNNEL && *k != MOUTH_PUCKER));
        // い では すぼめない
        assert_eq!(get(&p, MOUTH_PUCKER), 0.0);
        st.mouth = MouthShape::O;
        assert_eq!(get(&from_state_with(&st, Profile::Rich), MOUTH_PUCKER), 0.6);
    }
}
