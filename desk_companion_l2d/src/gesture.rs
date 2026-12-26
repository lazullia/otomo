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
pub const TEASE_CYCLE_S: f32 = 6.0;
const TEASE_EASE_S: f32 = 0.6;
const WRIST: (&str, f32, f32) = ("Param42", -0.59, 0.27);
const FOREARM: (&str, f32, f32) = ("Param41", -0.77, 0.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tease {
    Sway,
    Dangle,
    Flick,
    Still,
}

impl Tease {
    pub fn at(t: f32) -> Tease {
        let c = t.rem_euclid(TEASE_CYCLE_S);
        if c < 2.8 {
            Tease::Sway
        } else if c < 4.4 {
            Tease::Dangle
        } else if c < 4.8 {
            Tease::Flick
        } else {
            Tease::Still
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tease::Sway => "振る",
            Tease::Dangle => "垂らす",
            Tease::Flick => "上げる",
            Tease::Still => "止める",
        }
    }
}

fn keyed(t: f32, keys: &[(f32, f32)]) -> f32 {
    let Some(first) = keys.first() else { return 0.0 };
    if t <= first.0 {
        return first.1;
    }
    for w in keys.windows(2) {
        let ((t0, v0), (t1, v1)) = (w[0], w[1]);
        if t <= t1 {
            let k = ((t - t0) / (t1 - t0).max(1e-4)).clamp(0.0, 1.0);
            let k = k * k * (3.0 - 2.0 * k);
            return v0 + (v1 - v0) * k;
        }
    }
    keys.last().map_or(0.0, |k| k.1)
}

pub fn tease_offsets(t: f32) -> (f32, f32) {
    use std::f32::consts::TAU;
    let c = t.rem_euclid(TEASE_CYCLE_S);
    let win = keyed(c, &[(0.0, 0.3), (0.3, 1.0), (2.4, 1.0), (2.9, 0.0), (5.6, 0.0), (6.0, 0.3)]);
    let sway = 0.22 * (TAU * c / 1.1).sin() * win;
    let dip = keyed(
        c,
        &[(2.6, 0.0), (3.2, -0.30), (4.4, -0.30), (4.62, 0.22), (5.2, 0.22), (6.0, 0.0)],
    );
    let jig = if (3.2..4.4).contains(&c) {
        0.04 * (TAU * c / 0.3).sin()
    } else {
        0.0
    };
    (sway + dip + jig, 0.5 * dip)
}

#[derive(Debug, Clone, Default)]
pub struct Gestures {
    clips: Vec<(Hand, Clip, Clip)>,
    hand: Option<HandState>,
    flash: Option<(EyeFlash, f32)>,
    bored_s: f32,
    play_left: f32,
    tease_s: Option<f32>,
    cat_caught: bool,
    tug_t: f32,
    tease_cycle: u32,
    tease_rate: f32,
    tease_amp: f32,
    rng: u64,
}

fn next_rng(s: &mut u64) -> f32 {
    let mut x = if *s == 0 { 0x6765_7374_7572_6531 } else { *s };
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *s = x;
    ((x >> 32) as u32) as f32 / (u32::MAX as f32 + 1.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Rest,
    In,
    Hold,
    Out,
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

    pub fn stage(&self) -> (Hand, Stage) {
        match self.hand {
            Some(HandState::In(h, _)) => (h, Stage::In),
            Some(HandState::Hold(h)) => (h, Stage::Hold),
            Some(HandState::Out(h, _)) => (h, Stage::Out),
            _ => (Hand::Rest, Stage::Rest),
        }
    }

    pub fn play(&mut self, secs: f32) {
        if self.clip(Hand::Foxtail).is_some() {
            self.play_left = self.play_left.max(secs);
            self.bored_s = 0.0;
        }
    }

    pub fn stop_play(&mut self) {
        self.play_left = 0.0;
        self.bored_s = 0.0;
        self.cat_caught = false;
    }

    pub fn set_cat_caught(&mut self, caught: bool) {
        self.cat_caught = caught;
        if !caught {
            self.tug_t = 0.0;
        }
    }

    pub fn playing(&self) -> bool {
        self.play_left > 0.0
    }

    pub fn tease(&self) -> Option<(Tease, f32)> {
        self.tease_s.map(|t| (Tease::at(t), t))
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
                if h == Hand::Foxtail && want == Hand::Rest {
                    if self.tease_rate <= 0.0 {
                        self.tease_rate = 1.0;
                        self.tease_amp = 1.0;
                    }
                    let (t, dw, df) = if self.cat_caught {
                        let cur = self.tease_s.unwrap_or(0.0);
                        self.tug_t += dt;
                        let (bw, bf) = tease_offsets(cur);
                        let tug = 0.035 * (std::f32::consts::TAU * self.tug_t / 0.42).sin();
                        (cur, bw * 0.75 + tug, bf * 0.75 + tug * 0.4)
                    } else {
                        let step = dt * self.tease_rate;
                        let t = self.tease_s.map_or(0.0, |t| t + step);
                        let cyc = (t / TEASE_CYCLE_S).floor() as u32;
                        if cyc != self.tease_cycle {
                            self.tease_cycle = cyc;
                            self.tease_rate = 0.85 + 0.33 * next_rng(&mut self.rng);
                            self.tease_amp = 0.82 + 0.30 * next_rng(&mut self.rng);
                        }
                        let (w0, f0) = tease_offsets(t);
                        (t, w0 * self.tease_amp, f0 * self.tease_amp)
                    };
                    self.tease_s = Some(t);
                    let env = (t.max(self.tug_t) / TEASE_EASE_S)
                        .min(self.play_left.max(0.0) / TEASE_EASE_S);
                    let env = env.clamp(0.0, 1.0);
                    for ((id, lo, hi), d) in [(WRIST, dw), (FOREARM, df)] {
                        let b = out.iter().rev().find(|(k, _)| *k == id).map_or(0.0, |x| x.1);
                        out.push((id, (b + d * env).clamp(lo, hi)));
                    }
                } else {
                    self.tease_s = None;
                }
            }
            HandState::Out(h, t) => {
                if let Some(c) = self.clip(h) {
                    c.2.push(t, &mut out);
                }
            }
            HandState::Rest => {}
        }
        if !matches!(st, HandState::Hold(Hand::Foxtail)) {
            self.tease_s = None;
            self.tease_cycle = 0;
            self.tease_rate = 1.0;
            self.tease_amp = 1.0;
            self.cat_caught = false;
            self.tug_t = 0.0;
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

    #[test]
    fn play_starts_now_and_teases_within_range() {
        let mut g = Gestures::with_clips(vec![(
            Hand::Foxtail,
            clip("Param42", 0.0, 0.1),
            clip("Param42", 0.1, 0.0),
        )]);
        g.play(20.0);
        run(&mut g, 1.5, Hand::Rest, true);
        assert_eq!(g.stage(), (Hand::Foxtail, Stage::Hold));
        let mut seen = Vec::new();
        let mut phases = Vec::new();
        for _ in 0..(TEASE_CYCLE_S * 30.0) as usize {
            let v = g.step(1.0 / 30.0, Hand::Rest, true);
            let w = val(&v, "Param42").unwrap();
            assert!((-0.59..=0.27).contains(&w), "{w}");
            let f = val(&v, "Param41").unwrap();
            assert!((-0.77..=0.0).contains(&f), "{f}");
            seen.push(w);
            let p = g.tease().unwrap().0;
            if phases.last() != Some(&p) {
                phases.push(p);
            }
        }
        let lo = seen.iter().cloned().fold(f32::MAX, f32::min);
        let hi = seen.iter().cloned().fold(f32::MIN, f32::max);
        assert!(hi - lo > 0.3, "{lo} {hi}");
        assert!(phases.contains(&Tease::Sway) && phases.contains(&Tease::Flick));
        run(&mut g, 1.0, Hand::Finger, false);
        assert_eq!(g.tease(), None);
    }

    #[test]
    fn tease_offsets_are_continuous() {
        let mut prev = tease_offsets(0.0);
        let mut t = 0.0;
        while t < TEASE_CYCLE_S * 2.0 {
            t += 0.01;
            let now = tease_offsets(t);
            assert!((now.0 - prev.0).abs() < 0.05, "{t} {:?} {:?}", prev, now);
            assert!((now.1 - prev.1).abs() < 0.05, "{t}");
            prev = now;
        }
    }
}
