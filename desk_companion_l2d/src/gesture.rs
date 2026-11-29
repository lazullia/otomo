//! 2026-11-11: 仕草（目の切り替え・手の動き）。モデルに入っていて使っていなかった表情と動きを、
//! 今の反応に合わせて重ねる（オーナーの話「Live2D の動きを増やしたい」）。
//!
//! - 目（圈圈眼 key3・爱心眼 key4・> <眼 key5）: 照れ・困ったの返事の始めに数秒だけ
//! - 手（動き 竖手指・抚胸・狗尾草。出す動きと戻す動きの組）: 説明の返事は人差し指、ポモドーロを始めるときは胸に手、
//!   しばらく話しかけられないとき・ポモドーロの休憩中は、たまに猫じゃらしで遊ぶ
//!
//! 値は待機の動きと状態の後に上書きで当てる（`L2dModel::update` の順のまま。手は物理の入力より前）。
//! 前のめり（表情 前倾）も聞いている間に入れたが、オーナーの話「思ったより怖かった」で外した。

use crate::curves::{CurveMotion, Target};
pub use desk_companion_proto::look::{EyeFlash, Hand};
use std::path::Path;

const EYE_IDS: [&str; 3] = ["key3", "key4", "key5"];
/// 目を切り替えておく長さ・入り戻りの長さ（秒）
pub const FLASH_S: f32 = 2.2;
pub const FLASH_FADE_S: f32 = 0.15;

/// 出す動き・戻す動きのファイル名（拡張子なし。モデルの Animation の中）
fn hand_files(h: Hand) -> Option<(&'static str, &'static str)> {
    match h {
        Hand::Rest => None,
        Hand::Finger => Some(("竖手指切出来动画", "竖手指切回默认")),
        Hand::Chest => Some(("默认手切举手", "举手切默认手")),
        Hand::Foxtail => Some(("狗尾草切换出来", "狗尾草切回默认手")),
    }
}

/// 曲線を値の並びにしたもの（ID は読み込みのときに 1 度だけ持つ）
#[derive(Debug, Clone)]
struct Clip {
    duration: f32,
    curves: Vec<(&'static str, crate::curves::Curve)>,
}

impl Clip {
    fn from(m: CurveMotion) -> Self {
        Clip {
            duration: m.duration,
            curves: m
                .curves
                .into_iter()
                .filter(|c| c.target == Target::Parameter)
                .map(|c| {
                    let id: &'static str = Box::leak(c.id.clone().into_boxed_str());
                    (id, c)
                })
                .collect(),
        }
    }
    fn push(&self, t: f32, out: &mut Vec<(&'static str, f32)>) {
        let t = t.clamp(0.0, self.duration);
        out.extend(self.curves.iter().map(|(id, c)| (*id, c.eval(t))));
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum HandState {
    Rest,
    In(Hand, f32),
    Hold(Hand),
    Out(Hand, f32),
}

/// 猫じゃらしの間（秒）。退屈なあいだ、`FOXTAIL_EVERY_S` ごとに `FOXTAIL_HOLD_S` だけ遊ぶ
pub const FOXTAIL_EVERY_S: f32 = 240.0;
pub const FOXTAIL_HOLD_S: f32 = 7.0;

#[derive(Debug, Clone, Default)]
pub struct Gestures {
    clips: Vec<(Hand, Clip, Clip)>,
    hand: Option<HandState>,
    flash: Option<(EyeFlash, f32)>,
    /// 退屈な間の秒（猫じゃらしの間を数える）と、遊んでいる残り
    bored_s: f32,
    play_left: f32,
}

impl Gestures {
    /// 手の動きをモデルの Animation から読む（無いものは使わない）。読めた形の数を返す
    pub fn load(anim_dir: &Path) -> (Self, usize) {
        let mut g = Gestures::default();
        for h in [Hand::Finger, Hand::Chest, Hand::Foxtail] {
            let Some((a, b)) = hand_files(h) else { continue };
            let read = |n: &str| CurveMotion::load(&anim_dir.join(format!("{n}.motion3.json")));
            if let (Ok(i), Ok(o)) = (read(a), read(b)) {
                g.clips.push((h, Clip::from(i), Clip::from(o)));
            }
        }
        let n = g.clips.len();
        g.hand = Some(HandState::Rest);
        (g, n)
    }

    /// 目を数秒だけ切り替える
    pub fn flash(&mut self, f: EyeFlash) {
        self.flash = Some((f, 0.0));
    }

    /// 今の手の形（記録・確かめ用）
    pub fn hand(&self) -> Hand {
        match self.hand {
            Some(HandState::In(h, _) | HandState::Hold(h) | HandState::Out(h, _)) => h,
            _ => Hand::Rest,
        }
    }

    fn clip(&self, h: Hand) -> Option<&(Hand, Clip, Clip)> {
        self.clips.iter().find(|(k, _, _)| *k == h)
    }

    /// 1 コマ進めて、上書きする値を返す。`want` は話している間の手（Rest なら下ろす）、
    /// `bored` は猫じゃらしで遊んでよいとき（しばらく話しかけられない・休憩中。話している間は false）
    pub fn step(&mut self, dt: f32, want: Hand, bored: bool) -> Vec<(&'static str, f32)> {
        let mut out = Vec::new();
        // 目: 入り → 保つ → 戻り。指定が途切れないよう、3 つとも毎コマ書く
        let mut eye = [0.0f32; 3];
        if let Some((f, t)) = self.flash.as_mut() {
            *t += dt;
            let w = if *t < FLASH_FADE_S {
                *t / FLASH_FADE_S
            } else if *t < FLASH_S {
                1.0
            } else {
                1.0 - (*t - FLASH_S) / FLASH_FADE_S
            };
            if let Some(i) = EYE_IDS.iter().position(|id| *id == f.id()) {
                eye[i] = w.clamp(0.0, 1.0);
            }
            if *t >= FLASH_S + FLASH_FADE_S {
                self.flash = None;
            }
        }
        out.extend(EYE_IDS.iter().zip(eye).map(|(id, v)| (*id, v)));
        // 手（読めた動きが無ければ何もしない）
        if self.clips.is_empty() {
            return out;
        }
        if bored && want == Hand::Rest {
            // 間は、手を下ろしている間だけ数える（遊び終えてから次まで）
            if self.hand == Some(HandState::Rest) {
                self.bored_s += dt;
            }
            if self.play_left <= 0.0 && self.bored_s >= FOXTAIL_EVERY_S {
                self.bored_s = 0.0;
                self.play_left = FOXTAIL_HOLD_S;
            }
        } else {
            self.bored_s = 0.0;
            self.play_left = 0.0;
        }
        let goal = if want != Hand::Rest {
            want
        } else if self.play_left > 0.0 {
            Hand::Foxtail
        } else {
            Hand::Rest
        };
        let goal = if self.clip(goal).is_some() {
            goal
        } else {
            Hand::Rest
        };
        let st = self.hand.unwrap_or(HandState::Rest);
        // 動きの途中は最後まで流す（途中で切ると手が飛ぶ）。終わったら次を決める
        let st = match st {
            HandState::Rest if goal != Hand::Rest => HandState::In(goal, 0.0),
            HandState::In(h, t) => {
                let d = self.clip(h).map(|c| c.1.duration).unwrap_or(0.0);
                if t + dt >= d {
                    HandState::Hold(h)
                } else {
                    HandState::In(h, t + dt)
                }
            }
            HandState::Hold(h) if h != goal => HandState::Out(h, 0.0),
            HandState::Hold(h) => {
                if h == Hand::Foxtail && want == Hand::Rest {
                    self.play_left -= dt;
                }
                HandState::Hold(h)
            }
            HandState::Out(h, t) => {
                let d = self.clip(h).map(|c| c.2.duration).unwrap_or(0.0);
                if t + dt >= d {
                    HandState::Rest
                } else {
                    HandState::Out(h, t + dt)
                }
            }
            s => s,
        };
        self.hand = Some(st);
        match st {
            HandState::In(h, t) => {
                if let Some(c) = self.clip(h) {
                    c.1.push(t, &mut out);
                }
            }
            HandState::Hold(h) => {
                if let Some(c) = self.clip(h) {
                    c.1.push(c.1.duration, &mut out);
                }
            }
            HandState::Out(h, t) => {
                if let Some(c) = self.clip(h) {
                    c.2.push(t, &mut out);
                }
            }
            HandState::Rest => {}
        }
        out
    }

    #[cfg(test)]
    fn with_clips(clips: Vec<(Hand, CurveMotion, CurveMotion)>) -> Self {
        Gestures {
            clips: clips
                .into_iter()
                .map(|(h, a, b)| (h, Clip::from(a), Clip::from(b)))
                .collect(),
            hand: Some(HandState::Rest),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(id: &str, from: f32, to: f32) -> CurveMotion {
        CurveMotion::parse(&format!(
            r#"{{"Meta":{{"Duration":1.0,"Loop":true}},"Curves":[{{"Target":"Parameter","Id":"{id}","Segments":[0,{from},0,1,{to}]}}]}}"#
        ))
        .unwrap()
    }

    fn val(v: &[(&'static str, f32)], id: &str) -> Option<f32> {
        v.iter().rev().find(|(k, _)| *k == id).map(|(_, x)| *x)
    }

    fn run(g: &mut Gestures, secs: f32, want: Hand, bored: bool) -> Vec<(&'static str, f32)> {
        let mut last = Vec::new();
        for _ in 0..(secs * 30.0) as usize {
            last = g.step(1.0 / 30.0, want, bored);
        }
        last
    }

    #[test]
    fn eyes_ease_in_and_back_out() {
        let mut g = Gestures::default();
        g.flash(EyeFlash::Heart);
        let v = run(&mut g, 1.0, Hand::Rest, false);
        assert_eq!(val(&v, "key4"), Some(1.0));
        assert_eq!(val(&v, "key3"), Some(0.0));
        let v = run(&mut g, 2.0, Hand::Rest, false);
        assert_eq!(val(&v, "key4"), Some(0.0));
    }

    #[test]
    fn hand_goes_out_holds_and_comes_back_without_jumping() {
        let mut g = Gestures::with_clips(vec![
            (
                Hand::Finger,
                clip("Movement3", 0.0, 1.0),
                clip("Movement3", 1.0, 0.0),
            ),
            (
                Hand::Foxtail,
                clip("Movement1", 0.0, 1.0),
                clip("Movement1", 1.0, 0.0),
            ),
        ]);
        // 話している間は人差し指を立てたまま
        let v = run(&mut g, 3.0, Hand::Finger, false);
        assert_eq!(val(&v, "Movement3"), Some(1.0));
        assert_eq!(g.hand(), Hand::Finger);
        // 下ろす: 戻す動きを流してから何も書かない
        let v = run(&mut g, 0.5, Hand::Rest, false);
        let m = val(&v, "Movement3").unwrap();
        assert!(m > 0.0 && m < 1.0, "{m}");
        let v = run(&mut g, 1.0, Hand::Rest, false);
        assert_eq!(val(&v, "Movement3"), None);
        assert_eq!(g.hand(), Hand::Rest);
        // 読めていない形は下ろしたまま
        run(&mut g, 2.0, Hand::Chest, false);
        assert_eq!(g.hand(), Hand::Rest);
    }

    #[test]
    fn foxtail_only_after_a_while_bored_and_put_away_to_talk() {
        let mut g = Gestures::with_clips(vec![
            (
                Hand::Finger,
                clip("Movement3", 0.0, 1.0),
                clip("Movement3", 1.0, 0.0),
            ),
            (
                Hand::Foxtail,
                clip("Movement1", 0.0, 1.0),
                clip("Movement1", 1.0, 0.0),
            ),
        ]);
        run(&mut g, FOXTAIL_EVERY_S - 5.0, Hand::Rest, true);
        assert_eq!(g.hand(), Hand::Rest);
        run(&mut g, 7.0, Hand::Rest, true);
        assert_eq!(g.hand(), Hand::Foxtail);
        // 遊び終えたら戻す
        run(&mut g, FOXTAIL_HOLD_S + 2.0, Hand::Rest, true);
        assert_eq!(g.hand(), Hand::Rest);
        // 遊んでいる途中に話し始めたら、しまってから人差し指
        run(&mut g, FOXTAIL_EVERY_S + 2.0, Hand::Rest, true);
        assert_eq!(g.hand(), Hand::Foxtail);
        run(&mut g, 1.5, Hand::Finger, false);
        assert_eq!(g.hand(), Hand::Finger);
        // 退屈でなくなったら数え直す
        run(&mut g, 3.0, Hand::Rest, false);
        run(&mut g, FOXTAIL_EVERY_S - 5.0, Hand::Rest, true);
        assert_eq!(g.hand(), Hand::Rest);
    }
}
