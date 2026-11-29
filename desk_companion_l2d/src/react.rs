//! r156: 話し始め・眠いときの短い反応の仕草（約 2.0〜2.6 秒の滑らかな包絡線）。
//!
//! - `Bounce`（嬉しい）: 小さく 2 回うなずく（`ParamAngleY`）＋体の軽い弾み（`ParamBodyAngleY`）＋ `EyeSmile`、任意で控えめな `Startwinkle`
//! - `Fluster`（困った）: 小さく素早く首を横に振る（`ParamAngleX` ±6・減衰 3 周期）＋眉内側上げ＋ `SweatBurst1/2`＋目線そらし
//! - `NodOff`（眠い）: ゆっくり首が垂れて（`ParamAngleY` -12・`ParamAngleZ` +8、約 1.5 秒）からこっくり戻る、目が閉じかけ（`key6` は既定オフ）
//!
//! 口の開き・母音・口の形（`ParamMouthOpenY`・`JawOpen`・`ParamA..O`・`ParamMouthForm`）には触れない。
//! 値は `emotion`・`ambient` の後ろ（物理の前）で、現在の値に重みで重ねて返す。

use crate::ambient::{ANGLES, BROW_INNER_UP, EYE_BALL, TRACK};
#[cfg(test)]
use crate::emotion::Emotion;
use crate::params::{EYES, EYE_SMILE, SWEAT_SWITCH};
pub use desk_companion_proto::look::ReactionKind;

pub const BODY_Y: &str = "ParamBodyAngleY";
pub const STAR_TWINKLE: &str = "Startwinkle";
pub const SWEAT_BURST: &str = "SweatBurst1";
pub const KEY6: &str = "key6";

const DEFAULT_SEED: u64 = 0x736c_6565_7079_5231;
const RNG_MIX: u64 = 0x9e37_79b9_7f4a_7c15;

/// r156: 反応の調整値（定数表でまとめて後から調整しやすいようにする）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReactSpec {
    /// Bounce で `Startwinkle` を控えめに光らせる（既定オン）
    pub sparkle: bool,
    /// NodOff で `key6`（-_-）を重ねる（既定オフ）
    pub use_key6: bool,
}

impl Default for ReactSpec {
    fn default() -> Self {
        Self {
            sparkle: true,
            use_key6: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ActiveReaction {
    kind: ReactionKind,
    variant: u8,
    t: f32,
    duration: f32,
    spec: ReactSpec,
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

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, m: f32) -> f32 {
    a + (b - a) * m
}

fn duration_for(kind: ReactionKind) -> f32 {
    match kind {
        ReactionKind::Bounce => 2.2,
        ReactionKind::Fluster => 2.4,
        ReactionKind::NodOff => 2.6,
    }
}

fn envelope_at(kind: ReactionKind, t: f32, duration: f32) -> f32 {
    if t <= 0.0 || t >= duration {
        return 0.0;
    }
    match kind {
        ReactionKind::Bounce => {
            smoothstep(0.0, 0.14, t) * (1.0 - smoothstep(duration - 0.35, duration, t))
        }
        ReactionKind::Fluster => {
            smoothstep(0.0, 0.12, t) * (1.0 - smoothstep(duration - 0.35, duration, t))
        }
        ReactionKind::NodOff => {
            if t < 1.5 {
                smoothstep(0.0, 1.5, t)
            } else {
                1.0 - smoothstep(1.5, duration, t)
            }
        }
    }
}

#[derive(Default)]
struct EvalOut {
    env: f32,
    angle_delta: [f32; 3],
    body_y_delta: f32,
    eye_smile: Option<f32>,
    star_twinkle: Option<f32>,
    brow_inner_up: Option<f32>,
    eye_ball: Option<[f32; 2]>,
    sweat_switch: Option<f32>,
    sweat_burst: Option<f32>,
    eye_close_w: f32,
    key6: Option<f32>,
}

fn eval_reaction(a: ActiveReaction) -> EvalOut {
    let t = a.t;
    let d = a.duration;
    let env = envelope_at(a.kind, t, d);
    if env <= 1e-6 && t >= d {
        return EvalOut::default();
    }
    match a.kind {
        ReactionKind::Bounce => {
            // 2 回の素早い小さなうなずき（0..1.75 秒）と体の軽い弾み
            let nod_u = (t / 1.75).clamp(0.0, 1.0);
            let pulse = 0.5 * (1.0 - (4.0 * std::f32::consts::PI * nod_u).cos());
            let tilt_z = if a.variant % 2 == 0 {
                0.0
            } else {
                6.0 * (std::f32::consts::PI * nod_u).sin()
            };
            let star = if a.spec.sparkle && t > 0.15 && t < 1.5 {
                let su = ((t - 0.15) / 1.35).clamp(0.0, 1.0);
                Some((std::f32::consts::PI * su).sin() * env)
            } else {
                None
            };
            EvalOut {
                env,
                angle_delta: [0.0, -12.0 * pulse * env, tilt_z * env],
                body_y_delta: 8.0 * pulse * env,
                eye_smile: Some(1.0),
                star_twinkle: star,
                ..EvalOut::default()
            }
        }
        ReactionKind::Fluster => {
            let u = (t / d).clamp(0.0, 1.0);
            let sign = if a.variant % 2 == 0 { 1.0 } else { -1.0 };
            let shake = sign * 6.0 * (1.0 - 0.55 * u) * (std::f32::consts::TAU * 3.0 * u).sin();
            let burst = smoothstep(0.05, 0.90, u);
            EvalOut {
                env,
                angle_delta: [shake * env, 0.0, 0.0],
                brow_inner_up: Some(0.75),
                eye_ball: Some([sign * 0.6, -0.1]),
                sweat_switch: Some(1.0),
                sweat_burst: Some(burst),
                ..EvalOut::default()
            }
        }
        ReactionKind::NodOff => {
            let tilt_z = if a.variant % 2 == 0 { 8.0 } else { 7.5 };
            let (dy, dz, eye_w) = if t < 1.5 {
                let s = smoothstep(0.0, 1.5, t);
                let ew = smoothstep(0.15, 1.35, t);
                (-12.0 * s, tilt_z * s, ew)
            } else if t < 1.78 {
                let s = smoothstep(1.5, 1.78, t);
                (lerp(-12.0, 2.5, s), lerp(tilt_z, -1.5, s), 1.0 - s)
            } else {
                let s = smoothstep(1.78, d, t);
                (lerp(2.5, 0.0, s), lerp(-1.5, 0.0, s), 0.0)
            };
            let key6 = if a.spec.use_key6 && eye_w > 1e-4 {
                Some(0.8 * eye_w)
            } else {
                None
            };
            EvalOut {
                env,
                angle_delta: [0.0, dy, dz],
                eye_close_w: eye_w,
                key6,
                ..EvalOut::default()
            }
        }
    }
}

/// r156: 反応の仕草を 1 つ再生し、毎コマの上書き値を出す。
#[derive(Debug, Clone)]
pub struct Reactor {
    rng: u64,
    spec: ReactSpec,
    active: Option<ActiveReaction>,
}

impl Default for Reactor {
    fn default() -> Self {
        Self::with_seed(DEFAULT_SEED)
    }
}

impl Reactor {
    pub fn with_seed(seed: u64) -> Self {
        let mut rng = seed ^ RNG_MIX;
        for _ in 0..4 {
            xorshift64(&mut rng);
        }
        Self {
            rng,
            spec: ReactSpec::default(),
            active: None,
        }
    }

    pub fn with_spec(mut self, spec: ReactSpec) -> Self {
        self.spec = spec;
        self
    }

    pub fn spec(&self) -> ReactSpec {
        self.spec
    }

    /// 反応を始める（表示用の短い日本語ラベルを返す）。
    pub fn trigger(&mut self, kind: ReactionKind) -> &'static str {
        self.trigger_with(kind, self.spec)
    }

    pub fn trigger_with(&mut self, kind: ReactionKind, spec: ReactSpec) -> &'static str {
        let variant = ((xorshift64(&mut self.rng) >> 32) & 1) as u8;
        self.active = Some(ActiveReaction {
            kind,
            variant,
            t: 0.0,
            duration: duration_for(kind),
            spec,
        });
        kind.label()
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn current(&self) -> Option<ReactionKind> {
        self.active.map(|a| a.kind)
    }

    pub fn envelope(&self) -> f32 {
        match self.active {
            Some(a) => envelope_at(a.kind, a.t, a.duration),
            None => 0.0,
        }
    }

    /// 基準値 0（目は 1）に対して `dt` 秒進めた上書き値を返す。
    pub fn step(&mut self, dt: f32) -> Vec<(&'static str, f32)> {
        self.step_over(dt, &[])
    }

    /// `base`（`emotion` + `ambient` までの出力）に対して `dt` 秒進めた上書き値を返す。
    /// 終わったら空を返し、元の値への影響を完全に無くす。
    pub fn step_over(&mut self, dt: f32, base: &[(&'static str, f32)]) -> Vec<(&'static str, f32)> {
        let Some(mut a) = self.active else {
            return Vec::new();
        };
        let dt = dt.clamp(0.0, 0.1);
        a.t += dt;
        if a.t >= a.duration {
            self.active = None;
            return Vec::new();
        }
        self.active = Some(a);
        if a.t <= 0.0 {
            return Vec::new();
        }
        let ev = eval_reaction(a);
        if ev.env <= 1e-6
            && ev.angle_delta.iter().all(|d| d.abs() <= 1e-6)
            && ev.eye_close_w <= 1e-6
        {
            return Vec::new();
        }
        let base_of = |id: &str, default: f32| -> f32 {
            base.iter()
                .rev()
                .find(|(k, _)| *k == id)
                .map(|(_, v)| *v)
                .unwrap_or(default)
        };
        let mut out = Vec::with_capacity(14);
        for (idx, ((p_id, t_id), delta)) in
            ANGLES.into_iter().zip(TRACK).zip(ev.angle_delta).enumerate()
        {
            if delta.abs() > 1e-6 || (a.kind == ReactionKind::Fluster && idx == 0) {
                let v = (base_of(p_id, 0.0) + delta).clamp(-30.0, 30.0);
                out.push((p_id, v));
                out.push((t_id, v));
            }
        }
        if ev.body_y_delta.abs() > 1e-6 {
            let v = (base_of(BODY_Y, 0.0) + ev.body_y_delta).clamp(-30.0, 30.0);
            out.push((BODY_Y, v));
        }
        if let Some(target) = ev.eye_smile {
            out.push((EYE_SMILE, lerp(base_of(EYE_SMILE, 0.0), target, ev.env)));
        }
        if let Some(val) = ev.star_twinkle {
            if val > 1e-5 {
                out.push((STAR_TWINKLE, val.clamp(0.0, 1.0)));
            }
        }
        if let Some(target) = ev.brow_inner_up {
            out.push((
                BROW_INNER_UP,
                lerp(base_of(BROW_INNER_UP, 0.0), target, ev.env).clamp(0.0, 1.0),
            ));
        }
        if let Some([tx, ty]) = ev.eye_ball {
            out.push((
                EYE_BALL[0],
                lerp(base_of(EYE_BALL[0], 0.0), tx, ev.env).clamp(-1.0, 1.0),
            ));
            out.push((
                EYE_BALL[1],
                lerp(base_of(EYE_BALL[1], 0.0), ty, ev.env).clamp(-1.0, 1.0),
            ));
        }
        if let Some(sw) = ev.sweat_switch {
            if ev.env > 0.01 {
                out.push((SWEAT_SWITCH, sw));
            }
        }
        if let Some(burst) = ev.sweat_burst {
            out.push((SWEAT_BURST, burst.clamp(0.0, 1.0)));
        }
        if ev.eye_close_w > 1e-5 {
            for id in EYES {
                let b = base_of(id, 1.0);
                // まばたきで閉じているときはそのまま 0 に保つ
                let v = if b <= 0.0 {
                    0.0
                } else {
                    lerp(b, (b * 0.12).min(0.12), ev.eye_close_w)
                };
                out.push((id, v));
            }
        }
        if let Some(k6) = ev.key6 {
            out.push((KEY6, k6.clamp(0.0, 1.0)));
        }
        out
    }
}

/// r156: 眠い時間帯の待機状態（60〜120 秒ごとにランダムでこっくり反応を出す）。
#[derive(Debug, Clone)]
pub struct IdleSleepy {
    rng: u64,
    elapsed_s: f32,
    next_nod_s: f32,
}

impl Default for IdleSleepy {
    fn default() -> Self {
        Self::with_seed(DEFAULT_SEED ^ 0x1234_5678)
    }
}

impl IdleSleepy {
    pub fn with_seed(seed: u64) -> Self {
        let mut s = Self {
            rng: seed ^ RNG_MIX,
            elapsed_s: 0.0,
            next_nod_s: 90.0,
        };
        for _ in 0..4 {
            xorshift64(&mut s.rng);
        }
        s.next_nod_s = s.pick_interval();
        s
    }

    fn pick_interval(&mut self) -> f32 {
        let r = (xorshift64(&mut self.rng) >> 32) as u32;
        60.0 + (r as f32 / u32::MAX as f32) * 60.0
    }

    pub fn next_interval_s(&self) -> f32 {
        self.next_nod_s
    }

    /// `idle_sleepy` が true で反応中でないときだけ秒を数え、次のおこっくり時刻に達したら true を返す。
    pub fn step(&mut self, dt: f32, idle_sleepy: bool, reacting: bool) -> bool {
        if !idle_sleepy {
            self.elapsed_s = 0.0;
            return false;
        }
        if reacting {
            return false;
        }
        self.elapsed_s += dt.clamp(0.0, 0.1);
        if self.elapsed_s >= self.next_nod_s {
            self.elapsed_s = 0.0;
            self.next_nod_s = self.pick_interval();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORBIDDEN_LIPSYNC: &[&str] = &[
        "ParamMouthOpenY",
        "JawOpen",
        "ParamA",
        "ParamI",
        "ParamU",
        "ParamE",
        "ParamO",
        "ParamMouthForm",
        "MouthForm",
        "MouthFunnel",
        "Mouthpucker",
        "MouthX",
        "MouthPressLipOpen",
    ];

    fn val(v: &[(&'static str, f32)], id: &str) -> Option<f32> {
        v.iter().rev().find(|(k, _)| *k == id).map(|(_, x)| *x)
    }

    #[test]
    fn emotion_mapping_and_labels() {
        assert_eq!(ReactionKind::for_emotion(Emotion::Happy), Some(ReactionKind::Bounce));
        assert_eq!(
            ReactionKind::for_emotion(Emotion::Troubled),
            Some(ReactionKind::Fluster)
        );
        assert_eq!(
            ReactionKind::for_emotion(Emotion::Sleepy),
            Some(ReactionKind::NodOff)
        );
        assert_eq!(ReactionKind::for_emotion(Emotion::Calm), None);
        assert_eq!(ReactionKind::for_emotion(Emotion::Shy), None);
        assert_eq!(ReactionKind::for_emotion(Emotion::Sad), None);
        assert_eq!(ReactionKind::for_emotion(Emotion::Surprised), None);
        for k in ReactionKind::ALL {
            assert!(!k.label().is_empty());
        }
    }

    #[test]
    fn envelopes_start_at_zero_peak_and_end_with_no_override() {
        for kind in ReactionKind::ALL {
            let mut r = Reactor::with_seed(42);
            r.trigger(kind);
            assert!(r.is_active());
            assert_eq!(r.envelope(), 0.0, "{kind:?} must start at 0");
            let v0 = r.step(0.0);
            assert!(v0.is_empty(), "{kind:?} step(0.0) should not override");

            let mut peak_env = 0.0f32;
            let mut active_frames = 0usize;
            for _ in 0..300 {
                let v = r.step(1.0 / 60.0);
                peak_env = peak_env.max(r.envelope());
                if r.is_active() {
                    active_frames += 1;
                    for &(id, _) in &v {
                        assert!(
                            !FORBIDDEN_LIPSYNC.contains(&id),
                            "{kind:?} touched lipsync param {id}"
                        );
                    }
                } else {
                    assert!(v.is_empty(), "{kind:?} emitted override after finish");
                    break;
                }
            }
            assert!(!r.is_active(), "{kind:?} should finish within 5s");
            let dur = active_frames as f32 / 60.0;
            assert!(
                (1.9..=3.1).contains(&dur),
                "{kind:?} duration {dur}s out of 2.0-3.0s target"
            );
            assert!(peak_env > 0.9, "{kind:?} peak envelope {peak_env}");
            assert_eq!(r.envelope(), 0.0);
            assert!(r.step(1.0 / 60.0).is_empty());
        }
    }

    #[test]
    fn bounce_nods_body_bounces_and_respects_sparkle_flag() {
        let allowed = [
            "ParamAngleY",
            "AngleY",
            "ParamAngleZ",
            "AngleZ",
            BODY_Y,
            EYE_SMILE,
            STAR_TWINKLE,
        ];
        let mut r = Reactor::with_seed(7);
        r.trigger(ReactionKind::Bounce);
        let mut min_y = 0.0f32;
        let mut max_body_y = 0.0f32;
        let mut max_star = 0.0f32;
        let mut max_eye_smile = 0.0f32;
        while r.is_active() {
            let v = r.step(1.0 / 60.0);
            for &(id, x) in &v {
                assert!(allowed.contains(&id), "unexpected param {id}");
                assert!(!FORBIDDEN_LIPSYNC.contains(&id));
                if id == "ParamAngleY" {
                    min_y = min_y.min(x);
                }
                if id == BODY_Y {
                    max_body_y = max_body_y.max(x);
                }
                if id == STAR_TWINKLE {
                    max_star = max_star.max(x);
                }
                if id == EYE_SMILE {
                    max_eye_smile = max_eye_smile.max(x);
                }
            }
        }
        assert!(min_y < -4.0, "expected nod down, got {min_y}");
        assert!(max_body_y > 2.5, "expected body bounce, got {max_body_y}");
        assert!(max_eye_smile > 0.8);
        assert!(max_star > 0.5 && max_star <= 1.0, "{max_star}");

        // sparkle = false では Startwinkle を触らない
        let mut r_no = Reactor::with_seed(7).with_spec(ReactSpec {
            sparkle: false,
            ..Default::default()
        });
        r_no.trigger(ReactionKind::Bounce);
        while r_no.is_active() {
            let v = r_no.step(1.0 / 60.0);
            assert!(val(&v, STAR_TWINKLE).is_none());
        }
    }

    #[test]
    fn fluster_shakes_head_drives_sweat_and_glances() {
        let allowed = [
            "ParamAngleX",
            "AngleX",
            BROW_INNER_UP,
            SWEAT_SWITCH,
            SWEAT_BURST,
            "ParamEyeBallX",
            "ParamEyeBallY",
        ];
        let mut r = Reactor::with_seed(9);
        r.trigger(ReactionKind::Fluster);
        let (mut min_x, mut max_x) = (0.0f32, 0.0f32);
        let mut sign_changes = 0usize;
        let mut prev_sign = 0i8;
        let mut saw_switch = false;
        let (mut first_burst, mut last_burst) = (None, 0.0f32);
        let mut max_brow = 0.0f32;
        let mut max_eye_x = 0.0f32;
        while r.is_active() {
            let v = r.step(1.0 / 60.0);
            for &(id, _) in &v {
                assert!(allowed.contains(&id), "unexpected param {id}");
                assert!(!FORBIDDEN_LIPSYNC.contains(&id));
            }
            if let Some(x) = val(&v, "ParamAngleX") {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                let s = if x > 0.5 {
                    1
                } else if x < -0.5 {
                    -1
                } else {
                    0
                };
                if s != 0 && prev_sign != 0 && s != prev_sign {
                    sign_changes += 1;
                }
                if s != 0 {
                    prev_sign = s;
                }
                assert!(x.abs() <= 6.1, "{x}");
            }
            if val(&v, SWEAT_SWITCH) == Some(1.0) {
                saw_switch = true;
            }
            if let Some(b) = val(&v, SWEAT_BURST) {
                if first_burst.is_none() {
                    first_burst = Some(b);
                }
                last_burst = b;
            }
            if let Some(br) = val(&v, BROW_INNER_UP) {
                max_brow = max_brow.max(br);
            }
            if let Some(ex) = val(&v, "ParamEyeBallX") {
                max_eye_x = max_eye_x.max(ex.abs());
            }
        }
        assert!(min_x < -2.0 && max_x > 2.0, "{min_x} {max_x}");
        assert!(sign_changes >= 4, "expected 3 cycles, got {sign_changes} flips");
        assert!(saw_switch);
        assert!(first_burst.unwrap_or(1.0) < 0.05);
        assert!(last_burst > 0.95, "{last_burst}");
        assert!(max_brow > 0.5);
        assert!(max_eye_x > 0.4);
    }

    #[test]
    fn nod_off_droops_then_jerks_back_and_keeps_closed_blinks_closed() {
        let allowed = [
            "ParamAngleY",
            "AngleY",
            "ParamAngleZ",
            "AngleZ",
            EYES[0],
            EYES[1],
        ];
        let mut r = Reactor::with_seed(11);
        r.trigger(ReactionKind::NodOff);
        let mut min_y = 0.0f32;
        let mut max_y_after = 0.0f32;
        let mut max_z = 0.0f32;
        let mut min_eye = 1.0f32;
        for f in 0..200 {
            let v = r.step(1.0 / 60.0);
            if !r.is_active() {
                break;
            }
            for &(id, _) in &v {
                assert!(allowed.contains(&id), "unexpected param {id}");
                assert!(!FORBIDDEN_LIPSYNC.contains(&id));
                assert_ne!(id, KEY6, "key6 must not be used by default");
            }
            let t = (f + 1) as f32 / 60.0;
            if let Some(y) = val(&v, "ParamAngleY") {
                min_y = min_y.min(y);
                if t > 1.5 {
                    max_y_after = max_y_after.max(y);
                }
            }
            if let Some(z) = val(&v, "ParamAngleZ") {
                max_z = max_z.max(z);
            }
            if let Some(e) = val(&v, EYES[0]) {
                min_eye = min_eye.min(e);
            }
        }
        assert!(min_y <= -11.5, "expected droop to ~-12, got {min_y}");
        assert!(max_y_after > 1.0, "expected jerk back up, got {max_y_after}");
        assert!(max_z >= 7.0, "expected tilt ~8, got {max_z}");
        assert!(min_eye < 0.2, "expected eyes nearly closed, got {min_eye}");

        // 閉じているまばたき (0.0) は開けない
        let mut r2 = Reactor::with_seed(11);
        r2.trigger(ReactionKind::NodOff);
        let base = [(EYES[0], 0.0), (EYES[1], 0.0)];
        for _ in 0..90 {
            let v = r2.step_over(1.0 / 60.0, &base);
            if let Some(e) = val(&v, EYES[0]) {
                assert_eq!(e, 0.0);
            }
        }
    }

    #[test]
    fn idle_sleepy_triggers_between_60_and_120s_only_when_idle() {
        let mut idle = IdleSleepy::with_seed(123);
        let iv = idle.next_interval_s();
        assert!((60.0..=120.0).contains(&iv), "{iv}");

        // 眠い時間帯でなければ鳴らない
        for _ in 0..2000 {
            assert!(!idle.step(0.1, false, false));
        }

        // 反応中は進まない
        for _ in 0..2000 {
            assert!(!idle.step(0.1, true, true));
        }

        // 待機中なら 60〜120 秒のどこかで 1 回鳴る
        let mut fired_at = None;
        for i in 1..=1300 {
            if idle.step(0.1, true, false) {
                fired_at = Some(i as f32 * 0.1);
                break;
            }
        }
        let t = fired_at.expect("should fire within 130s");
        assert!((60.0..=121.0).contains(&t), "fired at {t}s");
        assert!((60.0..=120.0).contains(&idle.next_interval_s()));
    }
}
