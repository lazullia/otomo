//! r17: 状態の表情（proto の 3 つ。mock と同じ）より細かい「感情」と、その 2D モデルでの写し方。
//!
//! 状態の表情は `Emotion::expression` で 3 つのどれかに対応させ、目・眉・頬の赤み・涙だけをこの層で上書きする。
//! 頬の赤み（key7。モデルの 脸红）は「照れ」のときだけ（r16 までは、にこにこで毎回出ていた）。
//! r156: `Emotion::Sleepy`（眠い）と、眠い時間帯の待機用の軽い眠気 `apply_idle_sleepy` を追加。

use crate::params::{
    ParamSet, BLUSH, BROWS, EYES, EYE_SMILE, EYE_SQUINTS, SWEAT, SWEAT_SWITCH,
};
use crate::rest::{LunaRestState, RestPose};
pub use desk_companion_proto::look::Emotion;
#[cfg(test)]
use desk_companion_proto::state::Expression;

/// 涙（モデルの 流泪 が動かす key2。0〜1）
pub const TEARS: &str = "key2";

fn put(set: &mut ParamSet, id: &'static str, v: f32) {
    match set.values.iter_mut().find(|(k, _)| *k == id) {
        Some((_, x)) => *x = v,
        None => set.values.push((id, v)),
    }
}

fn get(set: &ParamSet, id: &str) -> Option<f32> {
    set.values.iter().find(|(k, _)| *k == id).map(|(_, v)| *v)
}

/// `from_state_with` で作った値に、感情の分を上書きする。値を近づける（Smoother）前に呼ぶ。
/// 頬の赤みと涙・目の細めは、どの感情でも必ず指定する（指定が途切れると、近づけずに既定の値へ飛ぶため）。
pub fn apply(set: &mut ParamSet, e: Emotion) {
    let (blush, tears) = match e {
        Emotion::Shy => (1.0, 0.0),
        Emotion::Sad => (0.0, 1.0),
        _ => (0.0, 0.0),
    };
    put(set, BLUSH, blush);
    put(set, TEARS, tears);
    let squint = if e == Emotion::Sleepy { 0.3 } else { 0.0 };
    for id in EYE_SQUINTS {
        put(set, id, squint);
    }
    match e {
        Emotion::Calm => put(set, EYE_SMILE, 0.3),
        Emotion::Shy => put(set, EYE_SMILE, 0.6),
        Emotion::Sad => {
            // 「困った」に対応させているので汗が出る。悲しいでは汗を消して、眉を深く下げる
            put(set, SWEAT, 0.0);
            put(set, SWEAT_SWITCH, 0.0);
            for b in BROWS {
                put(set, b, -1.0);
            }
        }
        Emotion::Surprised => {
            // 目は 0〜1.5（既定 1）。まばたきで閉じているときはそのまま
            for id in EYES {
                if let Some(v) = get(set, id) {
                    put(set, id, v * 1.3);
                }
            }
            for b in BROWS {
                put(set, b, 0.8);
            }
        }
        Emotion::Sleepy => {
            // r156: 目の開きを約 0.45 倍にする（まばたきで閉じているときは開けない）
            for id in EYES {
                if let Some(v) = get(set, id) {
                    put(set, id, v * 0.45);
                }
            }
            for b in BROWS {
                put(set, b, -0.3);
            }
            put(set, EYE_SMILE, 0.0);
        }
        Emotion::Happy | Emotion::Troubled => {}
    }
}

/// r156: 眠い時間帯の待機用の軽い眠気（開いている目を 0.7 倍にする。まばたきで閉じた目は開けない）。
pub fn apply_idle_sleepy(set: &mut ParamSet) {
    for id in EYES {
        if let Some(v) = get(set, id) {
            put(set, id, v * 0.7);
        }
    }
}

/// 休憩・うとうと・居眠り・寝起き・穏やかな目元・照れを表情目標へ重ねる。
/// まばたきで閉じている目（0.0）は開けない。
pub fn apply_rest(set: &mut ParamSet, rest: &RestPose, calm: bool) {
    let mut eye_scale = if rest.state == LunaRestState::WakingUp {
        rest.wake_eye_open.clamp(0.0, 1.0)
    } else {
        (1.0 - rest.sleep_depth).clamp(0.0, 1.0)
    };
    if rest.stretch > 0.01 {
        eye_scale *= (1.0 - 0.72 * rest.stretch).clamp(0.15, 1.0);
    }
    if eye_scale < 0.999 {
        for id in EYES {
            if let Some(v) = get(set, id) {
                if v > 0.0 {
                    put(set, id, (v * eye_scale).clamp(0.0, 1.5));
                }
            }
        }
    }
    if calm {
        if rest.smile_hint > 0.01 {
            let want = (0.3 + 0.55 * rest.smile_hint).clamp(0.0, 1.0);
            let cur = get(set, EYE_SMILE).unwrap_or(0.0);
            if want > cur {
                put(set, EYE_SMILE, want);
            }
        }
        if rest.shy_hint > 0.01 {
            let want = (0.75 * rest.shy_hint).clamp(0.0, 1.0);
            let cur = get(set, BLUSH).unwrap_or(0.0);
            if want > cur {
                put(set, BLUSH, want);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{from_state_with, Profile};
    use desk_companion_proto::state::{Blink, DisplayState};

    fn set_for(e: Emotion, blink: Blink) -> ParamSet {
        let s = DisplayState {
            visible: true,
            blink,
            expression: e.expression(),
            ..DisplayState::default()
        };
        let mut p = from_state_with(&s, Profile::Rich);
        apply(&mut p, e);
        p
    }

    #[test]
    fn blush_only_when_shy() {
        for e in [
            Emotion::Calm,
            Emotion::Happy,
            Emotion::Sad,
            Emotion::Troubled,
            Emotion::Surprised,
            Emotion::Sleepy,
        ] {
            assert_eq!(get(&set_for(e, Blink::Open), BLUSH), Some(0.0), "{e:?}");
        }
        assert_eq!(get(&set_for(Emotion::Shy, Blink::Open), BLUSH), Some(1.0));
    }

    #[test]
    fn sad_has_tears_without_sweat_and_troubled_keeps_sweat() {
        let p = set_for(Emotion::Sad, Blink::Open);
        assert_eq!(get(&p, TEARS), Some(1.0));
        assert_eq!(get(&p, SWEAT), Some(0.0));
        assert_eq!(get(&p, BROWS[0]), Some(-1.0));
        let p = set_for(Emotion::Troubled, Blink::Open);
        assert_eq!(get(&p, SWEAT), Some(1.0));
        assert_eq!(get(&p, TEARS), Some(0.0));
    }

    #[test]
    fn surprised_widens_open_eyes_only() {
        assert!(
            (get(&set_for(Emotion::Surprised, Blink::Open), EYES[0]).unwrap() - 1.3).abs() < 1e-6
        );
        assert_eq!(
            get(&set_for(Emotion::Surprised, Blink::Closed), EYES[0]),
            Some(0.0)
        );
    }

    /// r156: Sleepy は開いた目を 0.45 倍にし、閉じた目は開けず、眉・目細め・EyeSmile を整える
    #[test]
    fn sleepy_scales_open_eyes_keeps_closed_and_sets_brows_squint() {
        assert_eq!(Emotion::Sleepy.label(), "眠い");
        assert_eq!(Emotion::Sleepy.expression(), Expression::Neutral);

        let open = set_for(Emotion::Sleepy, Blink::Open);
        for id in EYES {
            assert!((get(&open, id).unwrap() - 0.45).abs() < 1e-6, "{id}");
        }
        for id in BROWS {
            assert!((get(&open, id).unwrap() + 0.3).abs() < 1e-6, "{id}");
        }
        assert_eq!(get(&open, EYE_SMILE), Some(0.0));
        for id in EYE_SQUINTS {
            assert!((get(&open, id).unwrap() - 0.3).abs() < 1e-6, "{id}");
        }
        assert_eq!(get(&open, BLUSH), Some(0.0));
        assert_eq!(get(&open, TEARS), Some(0.0));

        let closed = set_for(Emotion::Sleepy, Blink::Closed);
        for id in EYES {
            assert_eq!(get(&closed, id), Some(0.0), "{id}");
        }
    }

    /// r156: 待機時の軽い眠気も開いた目だけ 0.7 倍にし、閉じた目はそのまま
    #[test]
    fn idle_sleepy_scales_open_eyes_only() {
        let mut open = set_for(Emotion::Calm, Blink::Open);
        apply_idle_sleepy(&mut open);
        for id in EYES {
            assert!((get(&open, id).unwrap() - 0.7).abs() < 1e-6, "{id}");
        }

        let mut closed = set_for(Emotion::Calm, Blink::Closed);
        apply_idle_sleepy(&mut closed);
        for id in EYES {
            assert_eq!(get(&closed, id), Some(0.0), "{id}");
        }
    }

    #[test]
    fn ids_are_not_repeated() {
        for e in [
            Emotion::Calm,
            Emotion::Happy,
            Emotion::Shy,
            Emotion::Sad,
            Emotion::Troubled,
            Emotion::Surprised,
            Emotion::Sleepy,
        ] {
            let p = set_for(e, Blink::Open);
            let mut ids: Vec<_> = p.values.iter().map(|(k, _)| *k).collect();
            let n = ids.len();
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), n, "{e:?}");
        }
    }

    #[test]
    fn rest_sleep_closes_open_eyes_and_keeps_blink_closed() {
        let sleeping = RestPose {
            state: LunaRestState::Sleeping,
            sleep_depth: 1.0,
            ..RestPose::default()
        };
        let mut open = set_for(Emotion::Calm, Blink::Open);
        apply_rest(&mut open, &sleeping, true);
        for id in EYES {
            assert_eq!(get(&open, id), Some(0.0), "{id}");
        }
        let wake = RestPose {
            state: LunaRestState::WakingUp,
            wake_eye_open: 0.6,
            ..RestPose::default()
        };
        let mut closed = set_for(Emotion::Calm, Blink::Closed);
        apply_rest(&mut closed, &wake, true);
        for id in EYES {
            assert_eq!(get(&closed, id), Some(0.0));
        }
    }
}
