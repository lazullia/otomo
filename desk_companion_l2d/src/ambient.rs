//! r17: ゆらぎ（呼吸・頭と体のゆっくりした揺れ・話すときのうなずき・感情での首の傾き）。
//!
//! このモデルの髪・尻尾の物理は、頭の向き（ParamAngleX/Y/Z と、VTube Studio の顔の追いかけ用の AngleX/Y/Z）・
//! 体（ParamBodyAngleX/Z）・呼吸（ParamBreath）を入力にしている。待機の動き（IDLE.motion3.json）はこれらを動かさないので、
//! r16 までは入力が止まったままで、振り子も止まっていた。ここで入力を動かす。
//!
//! 揺れの周期と大きさは Framework のサンプル（LAppModel の CubismBreath。AngleX 15・6.5345 秒、AngleY 8・3.5345 秒、
//! AngleZ 10・5.5345 秒、BodyAngleX 4・15.5345 秒、Breath 0.5±0.5・3.2345 秒、重み 0.5）と同じ。
//! うなずき・首の傾きの大きさは仮置き。値は物理の前に当てる（`L2dModel::update` の順のまま）。

use crate::emotion::Emotion;
use crate::rest::{RestPose, BREATH_NORMAL_S};
use desk_companion_proto::state::MouthShape;

pub const ANGLES: [&str; 3] = ["ParamAngleX", "ParamAngleY", "ParamAngleZ"];
/// 顔の追いかけ用（物理の入力だけに使われている）
pub const TRACK: [&str; 3] = ["AngleX", "AngleY", "AngleZ"];
pub const BODY_X: &str = "ParamBodyAngleX";
pub const BODY_Y: &str = "ParamBodyAngleY";
pub const BODY_Z: &str = "ParamBodyAngleZ";
pub const BREATH: &str = "ParamBreath";

#[derive(Debug, Clone)]
pub struct Ambient {
    t: f32,
    breath_phase: f32,
    /// 口の開き（近づけたもの。0〜1）
    open: f32,
    /// 感情での傾き（近づけたもの。[X, Y, Z] 度）
    tilt: [f32; 3],
    /// r80: うなずきの残り（秒。`nod` で始める）
    nod_left: f32,
    /// r91: 考えている（`set_thinking`）。`think` はそこへ近づけた重み（0〜1）
    thinking: bool,
    think: f32,
    /// r93: 考え始めてから保つ残り（秒）。返事が早くても仕草が見えるように
    think_hold: f32,
    /// r151: 考えている仕草のポーズ・前のポーズからの補間（0〜1）・乱数状態
    pose: ThinkPose,
    prev_pose: ThinkPose,
    pose_mix: f32,
    first_keep: bool,
    rng: u64,
}

impl Default for Ambient {
    fn default() -> Self {
        Self {
            t: 0.0,
            breath_phase: 0.0,
            open: 0.0,
            tilt: [0.0; 3],
            nod_left: 0.0,
            thinking: false,
            think: 0.0,
            think_hold: 0.0,
            pose: ThinkPose::Ponder,
            prev_pose: ThinkPose::Ponder,
            pose_mix: 1.0,
            first_keep: true,
            rng: DEFAULT_SEED,
        }
    }
}

/// r151: 考えている仕草の種別
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThinkPose {
    #[default]
    Ponder,
    Wander,
    Hmm,
    Doze,
}

impl ThinkPose {
    pub const ALL: [ThinkPose; 4] = [
        ThinkPose::Ponder,
        ThinkPose::Wander,
        ThinkPose::Hmm,
        ThinkPose::Doze,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThinkPose::Ponder => "首をかしげて上を見る",
            ThinkPose::Wander => "目がきょろきょろ",
            ThinkPose::Hmm => "うーんと口をとがらせる",
            ThinkPose::Doze => "目を細めてゆらゆら",
        }
    }
}

/// r93: 考え始めたら、少なくともこの秒数は仕草を保つ（返事を考えるのはふだん 0.3〜0.5 秒）
pub const THINK_HOLD_S: f32 = 0.8;
/// r93: 仕草に入る速さ・戻る速さ（秒。指数で近づける時定数）
pub const THINK_IN_S: f32 = 0.12;
pub const THINK_OUT_S: f32 = 0.6;
/// r151: ポーズ切り替え時の補間時間（秒）
pub const THINK_BLEND_S: f32 = 0.35;

const DEFAULT_SEED: u64 = 0x517c_c1b7_2722_0a95;
const RNG_MIX: u64 = 0x9e37_79b9_7f4a_7c15;

/// r91: 考えているときの首の向き（[X, Y, Z] 度。少し横を向き、上を見て、首をかしげる）と目の向き（[X, Y]、-1〜1）。仮置き
/// r93: オーナーの話「あんまり考えてる仕草わかんないから、もう少し大げさでもいいかも」で約 2 倍に
pub const THINK_DEG: [f32; 3] = [-18.0, 14.0, -20.0];
pub const THINK_EYES: [f32; 2] = [-0.9, 0.9];
/// 目の向き（Cubism の標準の名前。モデルに無ければ当たらない）
pub const EYE_BALL: [&str; 2] = ["ParamEyeBallX", "ParamEyeBallY"];
/// r151: 考えている仕草の補助パラメータ（k > 0.01 のときだけ上書き）
pub const BROW_INNER_UP: &str = "BrowInnerUp";
pub const BROW_ANGLES: [&str; 2] = ["ParamBrowLAngle", "ParamBrowRAngle"];
pub use crate::params::EYE_SQUINTS;
pub const MOUTH_X: &str = "MouthX";
pub const MOUTH_PUCKER: &str = "Mouthpucker";
pub const CHEEK_PUFF: &str = "CheeckPuff";
pub const MOUTH_PRESS: &str = "MouthPressLipOpen";

/// r151: 各ポーズの基準値と揺れ（調整しやすいように定数表にまとめる）。プレビューで見て差が小さかったので顔の値はやや大きめ
#[derive(Clone, Copy)]
struct PoseSpec {
    head_deg: [f32; 3],
    wave_x: (f32, f32),
    wave_y: (f32, f32),
    wave_z: (f32, f32),
    body_z_off: f32,
    eyes: [f32; 2],
    eye_wave_x: (f32, f32),
    eye_wave_y: (f32, f32),
    eye_to_head_x: f32,
    brow_inner_up: f32,
    brow_angle: f32,
    eye_squint: f32,
    mouth_x: f32,
    mouth_pucker: f32,
    cheek_puff: f32,
    mouth_press: f32,
}

const ZERO_POSE: PoseSpec = PoseSpec {
    head_deg: [0.0, 0.0, 0.0],
    wave_x: (0.0, 1.0),
    wave_y: (0.0, 1.0),
    wave_z: (0.0, 1.0),
    body_z_off: 0.0,
    eyes: [0.0, 0.0],
    eye_wave_x: (0.0, 1.0),
    eye_wave_y: (0.0, 1.0),
    eye_to_head_x: 0.0,
    brow_inner_up: 0.0,
    brow_angle: 0.0,
    eye_squint: 0.0,
    mouth_x: 0.0,
    mouth_pucker: 0.0,
    cheek_puff: 0.0,
    mouth_press: 0.0,
};

const POSE_PONDER: PoseSpec = PoseSpec {
    head_deg: THINK_DEG,
    wave_x: (3.0, 4.1),
    wave_z: (4.0, 2.8),
    body_z_off: -3.0,
    eyes: THINK_EYES,
    eye_wave_y: (0.08, 2.1),
    ..ZERO_POSE
};

const POSE_WANDER: PoseSpec = PoseSpec {
    head_deg: [0.0, 12.0, 8.0],
    eyes: [0.0, 0.8],
    eye_wave_x: (0.85, 2.6),
    eye_to_head_x: 12.0,
    brow_inner_up: 1.0,
    ..ZERO_POSE
};

const POSE_HMM: PoseSpec = PoseSpec {
    head_deg: [12.0, -6.0, 20.0],
    wave_y: (2.5, 1.6),
    eyes: [0.7, -0.4],
    brow_angle: -0.9,
    mouth_x: 0.8,
    mouth_pucker: 1.0,
    cheek_puff: 0.6,
    ..ZERO_POSE
};

const POSE_DOZE: PoseSpec = PoseSpec {
    head_deg: [0.0, 6.0, 0.0],
    wave_x: (6.0, 4.5),
    wave_z: (12.0, 3.2),
    eyes: [-0.4, 0.5],
    eye_squint: 0.8,
    mouth_press: -0.3,
    ..ZERO_POSE
};

fn spec_for(pose: ThinkPose) -> &'static PoseSpec {
    match pose {
        ThinkPose::Ponder => &POSE_PONDER,
        ThinkPose::Wander => &POSE_WANDER,
        ThinkPose::Hmm => &POSE_HMM,
        ThinkPose::Doze => &POSE_DOZE,
    }
}

#[derive(Clone, Copy)]
struct PoseEval {
    head_deg: [f32; 3],
    body_z_off: f32,
    eyes: [f32; 2],
    brow_inner_up: f32,
    brow_angle: f32,
    eye_squint: f32,
    mouth_x: f32,
    mouth_pucker: f32,
    cheek_puff: f32,
    mouth_press: f32,
}

fn opt_wave(t: f32, (amp, period): (f32, f32)) -> f32 {
    if amp == 0.0 {
        0.0
    } else {
        wave(t, amp, period)
    }
}

fn eval_pose(pose: ThinkPose, t: f32) -> PoseEval {
    let s = spec_for(pose);
    let eye_x = s.eyes[0] + opt_wave(t, s.eye_wave_x);
    let eye_y = s.eyes[1] + opt_wave(t, s.eye_wave_y);
    PoseEval {
        head_deg: [
            s.head_deg[0] + opt_wave(t, s.wave_x) + s.eye_to_head_x * eye_x,
            s.head_deg[1] + opt_wave(t, s.wave_y),
            s.head_deg[2] + opt_wave(t, s.wave_z),
        ],
        body_z_off: s.body_z_off,
        eyes: [eye_x, eye_y],
        brow_inner_up: s.brow_inner_up,
        brow_angle: s.brow_angle,
        eye_squint: s.eye_squint,
        mouth_x: s.mouth_x,
        mouth_pucker: s.mouth_pucker,
        cheek_puff: s.cheek_puff,
        mouth_press: s.mouth_press,
    }
}

fn lerp(a: f32, b: f32, m: f32) -> f32 {
    a + (b - a) * m
}

impl PoseEval {
    fn lerp(a: Self, b: Self, m: f32) -> Self {
        Self {
            head_deg: [
                lerp(a.head_deg[0], b.head_deg[0], m),
                lerp(a.head_deg[1], b.head_deg[1], m),
                lerp(a.head_deg[2], b.head_deg[2], m),
            ],
            body_z_off: lerp(a.body_z_off, b.body_z_off, m),
            eyes: [lerp(a.eyes[0], b.eyes[0], m), lerp(a.eyes[1], b.eyes[1], m)],
            brow_inner_up: lerp(a.brow_inner_up, b.brow_inner_up, m),
            brow_angle: lerp(a.brow_angle, b.brow_angle, m),
            eye_squint: lerp(a.eye_squint, b.eye_squint, m),
            mouth_x: lerp(a.mouth_x, b.mouth_x, m),
            mouth_pucker: lerp(a.mouth_pucker, b.mouth_pucker, m),
            cheek_puff: lerp(a.cheek_puff, b.cheek_puff, m),
            mouth_press: lerp(a.mouth_press, b.mouth_press, m),
        }
    }
}

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = RNG_MIX;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// r80: 1 回のうなずきの長さ（秒）と深さ（度）
pub const NOD_S: f32 = 0.45;
pub const NOD_DEG: f32 = 9.0;

fn wave(t: f32, amp: f32, period: f32) -> f32 {
    amp * (std::f32::consts::TAU * t / period).sin()
}

fn mouth_open(m: MouthShape) -> f32 {
    match m {
        MouthShape::Closed => 0.0,
        MouthShape::I | MouthShape::U => 0.35,
        MouthShape::Open => 0.5,
        MouthShape::E => 0.6,
        MouthShape::O => 0.75,
        MouthShape::A => 1.0,
    }
}

fn tilt_for(e: Emotion) -> [f32; 3] {
    match e {
        Emotion::Calm => [0.0, 0.0, 0.0],
        Emotion::Happy => [0.0, 3.0, 6.0],
        Emotion::Shy => [-4.0, -5.0, -8.0],
        Emotion::Sad => [0.0, -10.0, 0.0],
        Emotion::Troubled => [0.0, -3.0, -6.0],
        Emotion::Surprised => [0.0, 6.0, 0.0],
        Emotion::Sleepy => [0.0, -4.0, 4.0],
    }
}

impl Ambient {
    /// r151: 指定した種で初期化する（最初の考える仕草も種から決まる）
    pub fn with_seed(seed: u64) -> Self {
        let mut rng = seed ^ RNG_MIX;
        for _ in 0..4 {
            xorshift64(&mut rng);
        }
        let idx = ((xorshift64(&mut rng) >> 32) as u32 % ThinkPose::ALL.len() as u32) as usize;
        let pose = ThinkPose::ALL[idx];
        Self {
            pose,
            prev_pose: pose,
            rng,
            ..Self::default()
        }
    }

    fn pick_other_pose(&mut self) -> ThinkPose {
        let cur = self.pose;
        let mut others = [ThinkPose::Ponder; 3];
        let mut n = 0;
        for p in ThinkPose::ALL {
            if p != cur {
                others[n] = p;
                n += 1;
            }
        }
        let r = (xorshift64(&mut self.rng) >> 32) as u32;
        others[(r % n as u32) as usize]
    }

    fn switch_pose(&mut self, next: ThinkPose) {
        if next == self.pose {
            return;
        }
        self.prev_pose = self.pose;
        self.pose = next;
        self.pose_mix = if self.think > 0.01 { 0.0 } else { 1.0 };
    }

    /// r151: 今の考えている仕草のポーズ
    pub fn thinking_pose(&self) -> ThinkPose {
        self.pose
    }

    /// r80: 1 回うなずく（相づちに合わせる）
    pub fn nod(&mut self) {
        self.nod_left = NOD_S;
    }

    /// r91: 考えているか（返事を考えている・調べものを待っている間）。切り替えはゆっくり（約 0.5 秒）
    pub fn set_thinking(&mut self, on: bool) {
        if on && !self.thinking {
            self.think_hold = THINK_HOLD_S;
            // r151: 立ち上がりごとに別のポーズをランダムに選ぶ（重みがまだ残っているときは飛ばして急変を防ぐ）
            if self.first_keep {
                self.first_keep = false;
            } else if self.think < 0.5 {
                let next = self.pick_other_pose();
                self.switch_pose(next);
            }
        }
        self.thinking = on;
    }

    /// r91: 考えている重み（0〜1。確かめ・記録用）
    pub fn thinking_weight(&self) -> f32 {
        self.think
    }

    /// dt 秒進めて、当てる値を返す。
    pub fn step(
        &mut self,
        dt: f32,
        mouth: MouthShape,
        emotion: Emotion,
    ) -> Vec<(&'static str, f32)> {
        self.step_with_rest(dt, mouth, emotion, None)
    }

    /// dt 秒進めて、休憩・伸び・居眠り・照れなどの姿勢も重ねた値を返す。
    pub fn step_with_rest(
        &mut self,
        dt: f32,
        mouth: MouthShape,
        emotion: Emotion,
        rest: Option<&RestPose>,
    ) -> Vec<(&'static str, f32)> {
        let dt = dt.clamp(0.0, 0.1);
        self.t += dt;
        let breath_period = rest
            .map(|r| r.breath_period_s.max(1.5))
            .unwrap_or(BREATH_NORMAL_S);
        self.breath_phase =
            (self.breath_phase + std::f32::consts::TAU * dt / breath_period) % std::f32::consts::TAU;
        let a = 1.0 - (-dt / 0.08).exp();
        self.open += (mouth_open(mouth) - self.open) * a;
        let b = 1.0 - (-dt / 0.4).exp();
        let want = tilt_for(emotion);
        for (c, w) in self.tilt.iter_mut().zip(want) {
            *c += (w - *c) * b;
        }
        let t = self.t;
        let sway_scale = rest.map(|r| r.sway_scale.clamp(0.15, 1.0)).unwrap_or(1.0);
        // 呼吸（重み 0.5 を掛けた大きさ）
        let mut ang = [
            wave(t, 7.5 * sway_scale, 6.5345),
            wave(t, 4.0 * sway_scale, 3.5345),
            wave(t, 5.0 * sway_scale, 5.5345),
        ];
        // 話すときのうなずき（口が開くほど少し下を向く）と、話している間の小さな揺れ
        ang[1] -= 6.0 * self.open;
        // r80: うなずき（下を向いて戻る）
        if self.nod_left > 0.0 {
            let k = 1.0 - self.nod_left / NOD_S;
            ang[1] -= NOD_DEG * (std::f32::consts::PI * k).sin();
            self.nod_left = (self.nod_left - dt).max(0.0);
        }
        ang[2] += 2.0 * self.open * (std::f32::consts::TAU * t / 0.9).sin();
        for (a, t) in ang.iter_mut().zip(self.tilt) {
            *a += t;
        }
        // r91: 考えている仕草（考えている間はゆらぎを半分にし、ゆっくり首を揺らす）。r93: すばやく入り、ゆっくり戻る。
        // 考え始めたら THINK_HOLD_S は保つ
        self.think_hold = (self.think_hold - dt).max(0.0);
        let on = self.thinking || self.think_hold > 0.0;
        let tau = if on { THINK_IN_S } else { THINK_OUT_S };
        let c = 1.0 - (-dt / tau).exp();
        self.think += (if on { 1.0 } else { 0.0 } - self.think) * c;
        if self.pose_mix < 1.0 {
            self.pose_mix = (self.pose_mix + dt / THINK_BLEND_S).min(1.0);
        }
        let p = if self.pose_mix < 1.0 {
            PoseEval::lerp(
                eval_pose(self.prev_pose, t),
                eval_pose(self.pose, t),
                self.pose_mix,
            )
        } else {
            eval_pose(self.pose, t)
        };
        let k = self.think;
        for (a, target) in ang.iter_mut().zip(p.head_deg) {
            *a = *a * (1.0 - 0.5 * k) + k * target;
        }
        let idle_w = (1.0 - k).clamp(0.0, 1.0);
        let mut extra_body_z = 0.0f32;
        let mut extra_body_y = 0.0f32;
        let mut extra_breath = 0.0f32;
        if let Some(rp) = rest {
            if idle_w > 0.01 {
                if rp.sleep_depth > 0.01 {
                    let sd = rp.sleep_depth.clamp(0.0, 1.0) * idle_w;
                    ang[1] -= 10.0 * sd;
                    ang[2] += 11.0 * sd;
                    extra_body_z += 3.0 * sd;
                }
                if rp.stretch > 0.01 {
                    let st = rp.stretch.clamp(0.0, 1.0) * idle_w;
                    ang[1] += 7.0 * st;
                    extra_body_y += 9.0 * st;
                    extra_breath += 0.35 * st;
                }
                if rp.shy_hint > 0.01 {
                    let sh = rp.shy_hint.clamp(0.0, 1.0) * idle_w;
                    ang[0] -= 7.0 * sh;
                    ang[2] -= 5.0 * sh;
                }
            }
        }
        for a in &mut ang {
            *a = a.clamp(-30.0, 30.0);
        }
        let mut v = Vec::with_capacity(24);
        for ((p_id, q_id), a) in ANGLES.into_iter().zip(TRACK).zip(ang) {
            v.push((p_id, a));
            v.push((q_id, a));
        }
        v.push((
            BODY_X,
            (wave(t, 2.0 * sway_scale, 15.5345) + 0.3 * ang[0]).clamp(-30.0, 30.0),
        ));
        v.push((
            BODY_Z,
            (wave(t, 1.5 * sway_scale, 7.3) + 0.3 * ang[2] + k * p.body_z_off + extra_body_z)
                .clamp(-30.0, 30.0),
        ));
        if extra_body_y.abs() > 1e-4 {
            v.push((BODY_Y, extra_body_y.clamp(-30.0, 30.0)));
        }
        v.push((
            BREATH,
            (0.5 + 0.5 * self.breath_phase.sin() + extra_breath).clamp(0.0, 1.0),
        ));
        if k > 0.01 {
            v.push((EYE_BALL[0], k * p.eyes[0]));
            v.push((EYE_BALL[1], k * p.eyes[1]));
            let push_extra = |v: &mut Vec<(&'static str, f32)>, id: &'static str, val: f32| {
                let scaled = k * val;
                if scaled.abs() > 1e-6 {
                    v.push((id, scaled));
                }
            };
            push_extra(&mut v, BROW_INNER_UP, p.brow_inner_up);
            for id in BROW_ANGLES {
                push_extra(&mut v, id, p.brow_angle);
            }
            for id in EYE_SQUINTS {
                push_extra(&mut v, id, p.eye_squint);
            }
            push_extra(&mut v, MOUTH_X, p.mouth_x);
            push_extra(&mut v, MOUTH_PUCKER, p.mouth_pucker);
            push_extra(&mut v, CHEEK_PUFF, p.cheek_puff);
            push_extra(&mut v, MOUTH_PRESS, p.mouth_press);
        } else if let Some(rp) = rest {
            if rp.shy_hint > 0.01 {
                let sh = rp.shy_hint.clamp(0.0, 1.0);
                v.push((EYE_BALL[0], (-0.55 * sh).clamp(-1.0, 1.0)));
                v.push((EYE_BALL[1], (-0.15 * sh).clamp(-1.0, 1.0)));
            }
            if rp.pout_hint > 0.01 && mouth == MouthShape::Closed {
                let pt = rp.pout_hint.clamp(0.0, 1.0);
                for id in BROW_ANGLES {
                    v.push((id, (-0.65 * pt).clamp(-1.0, 1.0)));
                }
                v.push((MOUTH_PUCKER, (0.8 * pt).clamp(0.0, 1.0)));
                v.push((CHEEK_PUFF, (0.45 * pt).clamp(0.0, 1.0)));
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn val(v: &[(&'static str, f32)], id: &str) -> f32 {
        v.iter().find(|(k, _)| *k == id).unwrap().1
    }

    /// r91: 考えている間は首をかしげて上・横を見て、やめると戻る
    #[test]
    fn thinking_tilts_and_returns() {
        let mut a = Ambient::default();
        a.set_thinking(true);
        let mut v = Vec::new();
        for _ in 0..180 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() > 0.95);
        assert!(val(&v, "ParamAngleZ") < -12.0, "{}", val(&v, "ParamAngleZ"));
        assert!(val(&v, "ParamAngleY") > 2.0);
        assert!(val(&v, "ParamEyeBallY") > 0.4);
        a.set_thinking(false);
        for _ in 0..240 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() < 0.01);
        assert!(v.iter().all(|(k, _)| !k.starts_with("ParamEyeBall")));
    }

    /// r93: 考えるのが短くても（0.3 秒）、仕草は入り切って少し保つ
    #[test]
    fn short_thinking_still_shows() {
        let mut a = Ambient::default();
        a.set_thinking(true);
        let mut peak = 0.0f32;
        for i in 0..90 {
            if i == 18 {
                a.set_thinking(false);
            }
            a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
            peak = peak.max(a.thinking_weight());
        }
        assert!(peak > 0.95, "{peak}");
        // 0.8 秒保ったあと戻り始める
        for _ in 0..180 {
            a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() < 0.05);
    }

    /// r80: うなずくと少しのあいだ下を向き、終わると戻る
    #[test]
    fn nod_looks_down_then_back() {
        let mut a = Ambient::default();
        let mut b = Ambient::default();
        b.nod();
        let mut min_diff = 0.0f32;
        for _ in 0..30 {
            let x = val(
                &a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm),
                "ParamAngleY",
            );
            let y = val(
                &b.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm),
                "ParamAngleY",
            );
            min_diff = min_diff.min(y - x);
        }
        assert!(min_diff < -NOD_DEG * 0.8, "{min_diff}");
        let x = val(
            &a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm),
            "ParamAngleY",
        );
        let y = val(
            &b.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm),
            "ParamAngleY",
        );
        assert!((y - x).abs() < 1e-3, "{x} {y}");
    }

    #[test]
    fn inputs_move_over_time_and_stay_in_range() {
        let mut a = Ambient::default();
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        let (mut blo, mut bhi) = (f32::MAX, f32::MIN);
        for _ in 0..(20 * 60) {
            let v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
            let x = val(&v, "ParamAngleX");
            lo = lo.min(x);
            hi = hi.max(x);
            let b = val(&v, BREATH);
            blo = blo.min(b);
            bhi = bhi.max(b);
            for (_, x) in &v {
                assert!(x.abs() <= 30.0);
            }
        }
        assert!(hi - lo > 10.0, "{lo} {hi}");
        assert!(blo >= 0.0 && bhi <= 1.0 && bhi - blo > 0.8, "{blo} {bhi}");
    }

    #[test]
    fn speaking_nods_and_sad_looks_down() {
        let mut calm = Ambient::default();
        let mut talk = Ambient::default();
        let mut sad = Ambient::default();
        let (mut c, mut t, mut s) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..120 {
            c = calm.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
            t = talk.step(1.0 / 60.0, MouthShape::A, Emotion::Calm);
            s = sad.step(1.0 / 60.0, MouthShape::Closed, Emotion::Sad);
        }
        assert!(val(&t, "ParamAngleY") < val(&c, "ParamAngleY") - 4.0);
        assert!(val(&s, "ParamAngleY") < val(&c, "ParamAngleY") - 8.0);
        assert_eq!(val(&c, "ParamAngleX"), val(&c, "AngleX"));
    }

    fn opt_val(v: &[(&'static str, f32)], id: &str) -> Option<f32> {
        v.iter().find(|(k, _)| *k == id).map(|(_, x)| *x)
    }

    fn ambient_starting_with(target: ThinkPose) -> Ambient {
        for seed in 0..256u64 {
            let a = Ambient::with_seed(seed);
            if a.thinking_pose() == target {
                return a;
            }
        }
        panic!("no seed found for {target:?}");
    }

    fn check_model_ranges(v: &[(&'static str, f32)]) {
        for &(id, x) in v {
            let ok = match id {
                "ParamAngleX" | "ParamAngleY" | "ParamAngleZ" | "AngleX" | "AngleY" | "AngleZ"
                | "ParamBodyAngleX" | "ParamBodyAngleY" | "ParamBodyAngleZ" => {
                    (-30.0..=30.0).contains(&x)
                }
                "ParamBreath" | BROW_INNER_UP | "LEyeSquint" | "REyeSquint" | MOUTH_PUCKER
                | CHEEK_PUFF => (0.0..=1.0).contains(&x),
                "ParamEyeBallX" | "ParamEyeBallY" | "ParamBrowLAngle" | "ParamBrowRAngle"
                | MOUTH_X | MOUTH_PRESS => (-1.0..=1.0).contains(&x),
                _ => panic!("unexpected param {id}"),
            };
            assert!(ok, "{id} out of range: {x}");
        }
    }

    fn assert_no_face_params_at_rest(v: &[(&'static str, f32)]) {
        let face_ids = [
            "ParamEyeBallX",
            "ParamEyeBallY",
            BROW_INNER_UP,
            "ParamBrowLAngle",
            "ParamBrowRAngle",
            "LEyeSquint",
            "REyeSquint",
            MOUTH_X,
            MOUTH_PUCKER,
            CHEEK_PUFF,
            MOUTH_PRESS,
        ];
        for &(id, _) in v {
            assert!(!face_ids.contains(&id), "face param {id} present at rest");
        }
    }

    /// r151: Wander は上を見ながら目がきょろきょろ動き、眉の内側が少し上がる
    #[test]
    fn wander_sweeps_eyes_and_raises_inner_brow() {
        let mut a = ambient_starting_with(ThinkPose::Wander);
        a.set_thinking(true);
        let mut v = Vec::new();
        for _ in 0..120 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() > 0.95);
        let (mut min_ex, mut max_ex) = (f32::MAX, f32::MIN);
        for _ in 0..360 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
            check_model_ranges(&v);
            let ex = val(&v, "ParamEyeBallX");
            min_ex = min_ex.min(ex);
            max_ex = max_ex.max(ex);
        }
        assert!(min_ex < -0.5, "{min_ex}");
        assert!(max_ex > 0.5, "{max_ex}");
        assert!(val(&v, "ParamEyeBallY") > 0.5);
        assert!(val(&v, BROW_INNER_UP) > 0.4);
        assert!(val(&v, "ParamAngleZ") > 3.0);
        assert!(val(&v, "ParamAngleY") > 5.0);

        a.set_thinking(false);
        for _ in 0..240 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() < 0.01);
        assert_no_face_params_at_rest(&v);
    }

    /// r151: Hmm は首を反対に大きく傾け、口をとがらせて小さく縦に揺れる
    #[test]
    fn hmm_puckers_mouth_and_tilts() {
        let mut a = ambient_starting_with(ThinkPose::Hmm);
        a.set_thinking(true);
        let mut v = Vec::new();
        for _ in 0..120 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() > 0.95);
        let (mut min_y, mut max_y) = (f32::MAX, f32::MIN);
        for _ in 0..120 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
            check_model_ranges(&v);
            let y = val(&v, "ParamAngleY");
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        assert!(max_y - min_y > 2.0, "{min_y} {max_y}");
        assert!(max_y < -1.0, "{max_y}");
        assert!(val(&v, MOUTH_PUCKER) > 0.4);
        assert!(val(&v, "ParamAngleZ") > 10.0);
        assert!(val(&v, MOUTH_X) > 0.3);
        assert!(val(&v, CHEEK_PUFF) > 0.15);
        assert!(val(&v, "ParamBrowLAngle") < -0.4);
        assert!(val(&v, "ParamBrowRAngle") < -0.4);
        assert!(val(&v, "ParamEyeBallX") > 0.4);
        assert!(val(&v, "ParamEyeBallY") < -0.2);

        a.set_thinking(false);
        for _ in 0..240 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() < 0.01);
        assert_no_face_params_at_rest(&v);
    }

    /// r151: Doze は目を細めて首を左右にゆっくり揺らす
    #[test]
    fn doze_squints_and_sways() {
        let mut a = ambient_starting_with(ThinkPose::Doze);
        a.set_thinking(true);
        let mut v = Vec::new();
        for _ in 0..120 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() > 0.95);
        let (mut min_z, mut max_z) = (f32::MAX, f32::MIN);
        for _ in 0..360 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
            check_model_ranges(&v);
            let z = val(&v, "ParamAngleZ");
            min_z = min_z.min(z);
            max_z = max_z.max(z);
        }
        assert!(min_z < -5.0, "{min_z}");
        assert!(max_z > 5.0, "{max_z}");
        assert!(val(&v, "LEyeSquint") > 0.4);
        assert!(val(&v, "REyeSquint") > 0.4);
        assert!(val(&v, MOUTH_PRESS) < -0.15);
        assert!(val(&v, "ParamEyeBallX") < -0.2);
        assert!(val(&v, "ParamEyeBallY") > 0.3);

        a.set_thinking(false);
        for _ in 0..240 {
            v = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() < 0.01);
        assert_no_face_params_at_rest(&v);
    }

    /// r151: 50 回の切り替えで同じポーズが連続せず、4 種すべて出る（種ごとに決定的）
    #[test]
    fn random_selection_no_immediate_repeat_and_all_poses() {
        let mut def = Ambient::default();
        def.set_thinking(true);
        assert_eq!(def.thinking_pose(), ThinkPose::Ponder);
        def.set_thinking(false);
        for _ in 0..210 {
            def.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        def.set_thinking(true);
        assert_ne!(def.thinking_pose(), ThinkPose::Ponder);

        let mut a = Ambient::with_seed(12345);
        let mut b = Ambient::with_seed(12345);
        let mut poses = Vec::with_capacity(50);
        for _ in 0..50 {
            a.set_thinking(true);
            b.set_thinking(true);
            let p = a.thinking_pose();
            assert_eq!(p, b.thinking_pose());
            poses.push(p);
            for _ in 0..90 {
                a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
                b.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
            }
            a.set_thinking(false);
            b.set_thinking(false);
            for _ in 0..210 {
                a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
                b.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
            }
            assert!(a.thinking_weight() < 0.5);
        }
        for w in poses.windows(2) {
            assert_ne!(w[0], w[1], "immediate repeat: {:?}", w[0]);
        }
        for p in ThinkPose::ALL {
            assert!(poses.contains(&p), "missing pose {p:?}");
            assert!(!p.label().is_empty());
        }
    }

    /// r151: 前の仕草の重みが 0.5 以上残っている間に考え直したときはポーズを替えない
    #[test]
    fn keeps_pose_while_weight_high() {
        let mut a = Ambient::default();
        a.set_thinking(true);
        for _ in 0..120 {
            a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert_eq!(a.thinking_pose(), ThinkPose::Ponder);
        a.set_thinking(false);
        // 戻りの時定数 0.6 秒なので 0.3 秒後は約 0.61 残る
        for _ in 0..18 {
            a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
        }
        assert!(a.thinking_weight() >= 0.5, "{}", a.thinking_weight());
        a.set_thinking(true);
        assert_eq!(a.thinking_pose(), ThinkPose::Ponder);
    }

    /// r151: 入り・途中のポーズ切り替え・戻りの全コマで頭と目が急変せず、範囲内に収まる
    #[test]
    fn continuous_across_think_in_switch_think_out_for_all_poses() {
        for start_pose in ThinkPose::ALL {
            let mut a = ambient_starting_with(start_pose);
            let mut prev = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
            let check_step = |a: &mut Ambient, prev: &mut Vec<(&'static str, f32)>| {
                let cur = a.step(1.0 / 60.0, MouthShape::Closed, Emotion::Calm);
                check_model_ranges(&cur);
                for id in ["ParamAngleX", "ParamAngleY", "ParamAngleZ"] {
                    let diff = (val(&cur, id) - val(prev, id)).abs();
                    assert!(
                        diff < 3.5,
                        "start={start_pose:?} pose={:?} {id} jumped {diff}",
                        a.thinking_pose()
                    );
                }
                for id in ["ParamEyeBallX", "ParamEyeBallY"] {
                    let c = opt_val(&cur, id).unwrap_or(0.0);
                    let p = opt_val(prev, id).unwrap_or(0.0);
                    let diff = (c - p).abs();
                    assert!(
                        diff < 0.2,
                        "start={start_pose:?} pose={:?} {id} jumped {diff}",
                        a.thinking_pose()
                    );
                }
                *prev = cur;
            };

            for _ in 0..30 {
                check_step(&mut a, &mut prev);
            }
            a.set_thinking(true);
            for _ in 0..120 {
                check_step(&mut a, &mut prev);
            }
            a.set_thinking(false);
            for _ in 0..240 {
                check_step(&mut a, &mut prev);
                if a.thinking_weight() < 0.45 {
                    break;
                }
            }
            assert!(a.thinking_weight() < 0.45 && a.thinking_weight() > 0.30);
            a.set_thinking(true);
            assert_ne!(a.thinking_pose(), start_pose);
            for _ in 0..120 {
                check_step(&mut a, &mut prev);
            }
            a.set_thinking(false);
            for _ in 0..240 {
                check_step(&mut a, &mut prev);
            }
            assert!(a.thinking_weight() < 0.01);
            assert_no_face_params_at_rest(&prev);
        }
    }

    #[test]
    fn rest_pose_drives_sleep_stretch_and_pout_safely() {
        let mut a = Ambient::default();
        let st = RestPose {
            stretch: 0.9,
            ..RestPose::default()
        };
        let v = a.step_with_rest(1.0 / 60.0, MouthShape::Closed, Emotion::Calm, Some(&st));
        check_model_ranges(&v);
        assert!(val(&v, BODY_Y) > 5.0);

        let pout = RestPose {
            pout_hint: 0.8,
            ..RestPose::default()
        };
        let v_p = a.step_with_rest(1.0 / 60.0, MouthShape::Closed, Emotion::Calm, Some(&pout));
        check_model_ranges(&v_p);
        assert!(val(&v_p, MOUTH_PUCKER) > 0.3);
        let v_talk = a.step_with_rest(1.0 / 60.0, MouthShape::A, Emotion::Calm, Some(&pout));
        assert!(opt_val(&v_talk, MOUTH_PUCKER).is_none());
    }
}
