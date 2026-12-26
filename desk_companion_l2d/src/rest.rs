//! ルナ自身の「くつろぎ・休憩・うとうと・居眠り・寝起き・照れ」の状態機械。
//!
//! こむぎ（猫）との遊び終わり・ポモドーロ休憩・暗い部屋・眠い時間帯・長時間の静けさに応じて、
//! 呼吸の深さ・伸び・うとうとこっくり・深い居眠り・起こされたときのパチパチ寝起きを滑らかに作る。

use std::f32::consts::PI;

pub use desk_companion_proto::look::LunaRestState;

const DEFAULT_SEED: u64 = 0x6c75_6e61_5245_5354;
const RNG_MIX: u64 = 0x9e37_79b9_7f4a_7c15;

pub const BREATH_NORMAL_S: f32 = 3.2345;
pub const BREATH_REST_S: f32 = 4.25;
pub const BREATH_SLEEP_S: f32 = 5.25;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RestCtx {
    /// 待機中で、会話・おやすみモード・読み上げ・呼びかけ窓オープン中でないか
    pub can_rest: bool,
    /// 聞いている・考えている・話している（割り込みトリガー）
    pub busy: bool,
    /// 今まさに猫じゃらしで遊んでいる最中か
    pub playing_cat: bool,
    /// こむぎが部屋にいるか
    pub cat_present: bool,
    /// こむぎが丸まって寝ているか
    pub cat_sleeping: bool,
    /// こむぎにスルーされた直後か
    pub cat_ignored: bool,
    /// ポモドーロ作業中
    pub pomo_work: bool,
    /// ポモドーロ休憩中
    pub pomo_break: bool,
    /// `--sleepy-hours` の時間帯
    pub sleepy_hours: bool,
    /// 23 時以降の夜ふけ（眠い時間帯に入る前からじわじわ眠くする）
    pub late_evening: bool,
    /// 部屋が暗い
    pub room_dark: bool,
    /// 最後の会話から経過した秒数
    pub quiet_secs: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RestPose {
    pub state: LunaRestState,
    /// 眠りの深さ（0.0=起きている、0.35=うとうと、1.0=熟睡）
    pub sleep_depth: f32,
    /// 呼吸周期（秒）
    pub breath_period_s: f32,
    /// 頭のゆらぎ倍率（0.28〜1.0）
    pub sway_scale: f32,
    /// 休憩中の小さな伸びの包絡線（0.0〜1.0）
    pub stretch: f32,
    /// こむぎと遊ぶ／隣で見守るときの穏やかな目元（0.0〜1.0）
    pub smile_hint: f32,
    /// こむぎにスルーされたときのちょっとムッとした顔（0.0〜1.0）
    pub pout_hint: f32,
    /// 遊んでいるところを見られたときの照れ（0.0〜1.0）
    pub shy_hint: f32,
    /// 寝起きのパチパチ目の開き倍率（0.0〜1.0。通常 1.0）
    pub wake_eye_open: f32,
    /// 休憩中にふとこむぎへ視線を落とす合図
    pub glance_cat: bool,
    /// 動きが大きくフル FPS で描きたい状態か
    pub needs_full_fps: bool,
}

impl Default for RestPose {
    fn default() -> Self {
        Self {
            state: LunaRestState::Awake,
            sleep_depth: 0.0,
            breath_period_s: BREATH_NORMAL_S,
            sway_scale: 1.0,
            stretch: 0.0,
            smile_hint: 0.0,
            pout_hint: 0.0,
            shy_hint: 0.0,
            wake_eye_open: 1.0,
            glance_cat: false,
            needs_full_fps: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestEvent {
    StateChanged(LunaRestState),
    /// うとうと中のこっくり（`ReactionKind::NodOff` の合図）
    DozeNod,
    /// 遊び中に話しかけられた
    CaughtPlaying,
    /// 居眠り中に話しかけられて起きた
    WokenFromSleep,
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

fn approach(cur: f32, target: f32, dt: f32, tau: f32) -> f32 {
    if tau <= 1e-6 {
        return target;
    }
    let a = 1.0 - (-dt / tau).exp();
    cur + (target - cur) * a
}

#[derive(Debug, Clone)]
pub struct LunaRest {
    rng: u64,
    state: LunaRestState,
    elapsed: f32,
    duration: f32,
    sleepiness: f32,
    was_playing: bool,
    just_played: bool,
    doze_nods_left: u8,
    doze_nod_timer: f32,
    stretch_wait: f32,
    stretch_elapsed: Option<f32>,
    glance_wait: f32,
    sleepy_afterglow: f32,
    sleep_depth: f32,
    breath_period_s: f32,
    sway_scale: f32,
    smile_hint: f32,
    pout_hint: f32,
    shy_hint: f32,
    daily_naps: u32,
}

impl Default for LunaRest {
    fn default() -> Self {
        Self::with_seed(DEFAULT_SEED)
    }
}

impl LunaRest {
    pub fn with_seed(seed: u64) -> Self {
        let mut rng = seed ^ RNG_MIX;
        for _ in 0..4 {
            xorshift64(&mut rng);
        }
        let mut s = Self {
            rng,
            state: LunaRestState::Awake,
            elapsed: 0.0,
            duration: 0.0,
            sleepiness: 0.10,
            was_playing: false,
            just_played: false,
            doze_nods_left: 0,
            doze_nod_timer: 45.0,
            stretch_wait: 55.0,
            stretch_elapsed: None,
            glance_wait: 20.0,
            sleepy_afterglow: 0.0,
            sleep_depth: 0.0,
            breath_period_s: BREATH_NORMAL_S,
            sway_scale: 1.0,
            smile_hint: 0.0,
            pout_hint: 0.0,
            shy_hint: 0.0,
            daily_naps: 0,
        };
        s.stretch_wait = s.rand_range(40.0, 80.0);
        s.glance_wait = s.rand_range(14.0, 28.0);
        s
    }

    fn rand_01(&mut self) -> f32 {
        let r = (xorshift64(&mut self.rng) >> 32) as u32;
        r as f32 / (u32::MAX as f32 + 1.0)
    }

    fn rand_range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.rand_01()
    }

    pub fn state(&self) -> LunaRestState {
        self.state
    }

    pub fn has_sleepy_afterglow(&self) -> bool {
        self.sleepy_afterglow > 0.0
    }

    pub fn daily_naps(&self) -> u32 {
        self.daily_naps
    }

    pub fn reset_daily_naps(&mut self) {
        self.daily_naps = 0;
    }

    pub fn daily_summary(&self) -> Option<&'static str> {
        match self.daily_naps {
            0 => None,
            1 => Some("ルナも少しうたた寝していた"),
            _ => Some("ルナものんびり居眠りしていた"),
        }
    }

    fn set_state(&mut self, next: LunaRestState, duration: f32, events: &mut Vec<RestEvent>) {
        if self.state == next {
            return;
        }
        self.state = next;
        self.elapsed = 0.0;
        self.duration = duration;
        if next != LunaRestState::Resting {
            self.stretch_elapsed = None;
        }
        if next == LunaRestState::Resting {
            self.stretch_wait = self.rand_range(35.0, 75.0);
            self.glance_wait = self.rand_range(12.0, 26.0);
        }
        if next == LunaRestState::Sleeping {
            self.daily_naps = self.daily_naps.saturating_add(1);
        }
        events.push(RestEvent::StateChanged(next));
    }

    fn enter_dozing(&mut self, events: &mut Vec<RestEvent>) {
        self.doze_nods_left = if self.rand_01() < 0.5 { 2 } else { 3 };
        self.doze_nod_timer = self.rand_range(35.0, 75.0);
        self.set_state(LunaRestState::Dozing, 0.0, events);
    }

    /// 頭をなでる・つつく等のタッチ時に状態を更新する。
    pub fn on_touch(&mut self) -> Vec<RestEvent> {
        let mut events = Vec::new();
        match self.state {
            LunaRestState::Sleeping => {
                self.set_state(LunaRestState::WakingUp, 1.15, &mut events);
                self.sleepy_afterglow = 12.0;
                events.push(RestEvent::WokenFromSleep);
            }
            LunaRestState::Dozing => {
                self.set_state(LunaRestState::WakingUp, 0.75, &mut events);
                self.sleepy_afterglow = 6.0;
            }
            _ if self.was_playing => {
                self.set_state(LunaRestState::Busted, 1.4, &mut events);
                events.push(RestEvent::CaughtPlaying);
            }
            _ => {}
        }
        events
    }

    pub fn step(&mut self, dt: f32, ctx: RestCtx) -> (RestPose, Vec<RestEvent>) {
        let dt = dt.clamp(0.0, 0.25);
        self.elapsed += dt;
        if self.sleepy_afterglow > 0.0 {
            self.sleepy_afterglow = (self.sleepy_afterglow - dt).max(0.0);
        }
        let mut events = Vec::new();
        let night_push = ctx.sleepy_hours || ctx.room_dark;

        // 遊びが自然に終わった直後を検知
        if self.was_playing && !ctx.playing_cat && !ctx.busy {
            self.just_played = true;
        }

        // 眠気の推移
        match self.state {
            LunaRestState::Sleeping => {
                let floor = if night_push { 0.45 } else { 0.05 };
                self.sleepiness = (self.sleepiness - 0.004 * dt).max(floor);
            }
            LunaRestState::Dozing => {
                self.sleepiness = (self.sleepiness + 0.005 * dt).min(1.0);
            }
            _ if ctx.busy || ctx.playing_cat => {
                if !night_push {
                    self.sleepiness = (self.sleepiness - 0.03 * dt).max(0.05);
                }
            }
            _ if ctx.can_rest => {
                if night_push {
                    let rate = if ctx.cat_sleeping { 0.014 } else { 0.010 };
                    self.sleepiness = (self.sleepiness + rate * dt).min(1.0);
                } else if ctx.late_evening && !ctx.pomo_work {
                    // 23 時以降は --sleepy-hours に入る前からゆるやかに眠気が増す
                    self.sleepiness = (self.sleepiness + 0.0045 * dt).min(0.85);
                } else if ctx.quiet_secs >= 900.0 && ctx.cat_sleeping && !ctx.pomo_work {
                    // 昼間でも長時間静かでこむぎも隣で寝ていたらじわじわ眠くなる
                    self.sleepiness = (self.sleepiness + 0.0022 * dt).min(0.85);
                } else {
                    self.sleepiness = (self.sleepiness - 0.002 * dt).max(0.08);
                }
            }
            _ => {}
        }

        let mut glance_cat = false;

        // 割り込み（話しかけ・考え中・発話中）
        if ctx.busy {
            match self.state {
                LunaRestState::Sleeping => {
                    self.set_state(LunaRestState::WakingUp, 1.15, &mut events);
                    self.sleepy_afterglow = 15.0;
                    events.push(RestEvent::WokenFromSleep);
                }
                LunaRestState::Dozing => {
                    self.set_state(LunaRestState::WakingUp, 0.70, &mut events);
                    self.sleepy_afterglow = 8.0;
                }
                LunaRestState::Awake | LunaRestState::Resting if self.was_playing => {
                    self.set_state(LunaRestState::Busted, 1.5, &mut events);
                    events.push(RestEvent::CaughtPlaying);
                }
                LunaRestState::WakingUp | LunaRestState::Busted => {
                    if self.elapsed >= self.duration {
                        self.set_state(LunaRestState::Awake, 0.0, &mut events);
                    }
                }
                LunaRestState::Resting => {
                    self.set_state(LunaRestState::Awake, 0.0, &mut events);
                }
                LunaRestState::Awake => {}
            }
            self.was_playing = false;
            self.just_played = false;
            let pose = self.build_pose(dt, ctx, false);
            return (pose, events);
        }

        // 寝起き・見られた照れの短時間トランジション
        if matches!(self.state, LunaRestState::WakingUp | LunaRestState::Busted) {
            if self.elapsed >= self.duration {
                self.set_state(LunaRestState::Awake, 0.0, &mut events);
            }
            self.was_playing = ctx.playing_cat;
            let pose = self.build_pose(dt, ctx, false);
            return (pose, events);
        }

        // 猫じゃらしで遊んでいる間は Awake に戻す
        if ctx.playing_cat {
            if self.state != LunaRestState::Awake {
                self.set_state(LunaRestState::Awake, 0.0, &mut events);
            }
            self.was_playing = true;
            self.just_played = false;
            let pose = self.build_pose(dt, ctx, false);
            return (pose, events);
        }
        self.was_playing = false;

        if !ctx.can_rest {
            if self.state != LunaRestState::Awake {
                self.set_state(LunaRestState::Awake, 0.0, &mut events);
            }
            let pose = self.build_pose(dt, ctx, false);
            return (pose, events);
        }

        match self.state {
            LunaRestState::Awake => {
                let doze_th = if night_push { 0.42 } else { 0.80 };
                if self.sleepiness >= doze_th && ctx.quiet_secs >= 30.0 && !ctx.pomo_work {
                    self.just_played = false;
                    self.enter_dozing(&mut events);
                } else if self.just_played {
                    self.just_played = false;
                    let dur = self.rand_range(80.0, 180.0);
                    self.set_state(LunaRestState::Resting, dur, &mut events);
                } else if (ctx.pomo_break && ctx.quiet_secs >= 20.0)
                    || (ctx.cat_sleeping && ctx.quiet_secs >= 90.0 && self.elapsed >= 40.0)
                {
                    let dur = self.rand_range(90.0, 210.0);
                    self.set_state(LunaRestState::Resting, dur, &mut events);
                }
            }
            LunaRestState::Resting => {
                if let Some(el) = self.stretch_elapsed.as_mut() {
                    *el += dt;
                    if *el >= 2.6 {
                        self.stretch_elapsed = None;
                        self.stretch_wait = self.rand_range(50.0, 100.0);
                    }
                } else {
                    self.stretch_wait -= dt;
                    if self.stretch_wait <= 0.0 && !night_push && !ctx.pomo_work {
                        self.stretch_elapsed = Some(0.0);
                    }
                }
                if ctx.cat_present && self.stretch_elapsed.is_none() {
                    self.glance_wait -= dt;
                    if self.glance_wait <= 0.0 {
                        glance_cat = true;
                        self.glance_wait = self.rand_range(18.0, 36.0);
                    }
                }
                let doze_th = if night_push { 0.45 } else { 0.80 };
                if self.sleepiness >= doze_th
                    && self.stretch_elapsed.is_none()
                    && !ctx.pomo_work
                {
                    self.enter_dozing(&mut events);
                } else if self.elapsed >= self.duration && self.stretch_elapsed.is_none() {
                    self.set_state(LunaRestState::Awake, 0.0, &mut events);
                }
            }
            LunaRestState::Dozing => {
                if ctx.pomo_work || (!night_push && self.sleepiness < 0.30) {
                    self.set_state(LunaRestState::WakingUp, 0.8, &mut events);
                } else {
                    self.doze_nod_timer -= dt;
                    if self.doze_nod_timer <= 0.0 {
                        events.push(RestEvent::DozeNod);
                        if self.doze_nods_left <= 1 {
                            let dur = if night_push {
                                self.rand_range(480.0, 1200.0)
                            } else {
                                self.rand_range(180.0, 420.0)
                            };
                            self.set_state(LunaRestState::Sleeping, dur, &mut events);
                        } else {
                            self.doze_nods_left -= 1;
                            self.doze_nod_timer = self.rand_range(45.0, 85.0);
                        }
                    }
                }
            }
            LunaRestState::Sleeping => {
                if ctx.pomo_work || (!night_push && self.elapsed >= self.duration) {
                    self.set_state(LunaRestState::WakingUp, 1.2, &mut events);
                    self.sleepiness = 0.20;
                }
            }
            LunaRestState::WakingUp | LunaRestState::Busted => {}
        }

        let pose = self.build_pose(dt, ctx, glance_cat);
        (pose, events)
    }

    fn build_pose(&mut self, dt: f32, ctx: RestCtx, glance_cat: bool) -> RestPose {
        let target_sleep = match self.state {
            LunaRestState::Sleeping => 1.0,
            LunaRestState::Dozing => 0.38,
            LunaRestState::WakingUp => {
                let u = (self.elapsed / self.duration.max(0.1)).clamp(0.0, 1.0);
                1.0 - smoothstep(0.0, 1.0, u)
            }
            _ => 0.0,
        };
        self.sleep_depth = approach(self.sleep_depth, target_sleep, dt, 0.55);

        let target_breath = match self.state {
            LunaRestState::Sleeping => BREATH_SLEEP_S,
            LunaRestState::Dozing => 4.6,
            LunaRestState::Resting => BREATH_REST_S,
            _ => BREATH_NORMAL_S,
        };
        self.breath_period_s = approach(self.breath_period_s, target_breath, dt, 1.5);

        let target_sway = match self.state {
            LunaRestState::Sleeping => 0.28,
            LunaRestState::Dozing => 0.55,
            LunaRestState::Resting => 0.75,
            _ => 1.0,
        };
        self.sway_scale = approach(self.sway_scale, target_sway, dt, 0.8);

        let target_smile = if ctx.playing_cat && !ctx.cat_ignored {
            0.55
        } else if self.state == LunaRestState::Resting && ctx.cat_present {
            0.35
        } else {
            0.0
        };
        self.smile_hint = approach(self.smile_hint, target_smile, dt, 0.35);

        let target_pout = if ctx.cat_ignored { 0.85 } else { 0.0 };
        self.pout_hint = approach(self.pout_hint, target_pout, dt, 0.20);

        let target_shy = if self.state == LunaRestState::Busted {
            let u = (self.elapsed / self.duration.max(0.1)).clamp(0.0, 1.0);
            smoothstep(0.0, 0.15, u) * (1.0 - smoothstep(0.65, 1.0, u))
        } else {
            0.0
        };
        self.shy_hint = approach(self.shy_hint, target_shy, dt, 0.12);

        let stretch = self.stretch_elapsed.map_or(0.0, |el| {
            let u = (el / 2.6).clamp(0.0, 1.0);
            (PI * u).sin().max(0.0).powf(0.85)
        });

        let wake_eye_open = if self.state == LunaRestState::WakingUp {
            let u = (self.elapsed / self.duration.max(0.1)).clamp(0.0, 1.0);
            let base = smoothstep(0.0, 0.9, u);
            let blink1 = 1.0 - 0.85 * (-((u - 0.35) / 0.06).powi(2)).exp();
            let blink2 = 1.0 - 0.75 * (-((u - 0.68) / 0.06).powi(2)).exp();
            (base * blink1 * blink2).clamp(0.0, 1.0)
        } else {
            1.0
        };

        let needs_full_fps =
            matches!(self.state, LunaRestState::WakingUp | LunaRestState::Busted) || stretch > 0.01;

        RestPose {
            state: self.state,
            sleep_depth: self.sleep_depth,
            breath_period_s: self.breath_period_s,
            sway_scale: self.sway_scale,
            stretch,
            smile_hint: self.smile_hint,
            pout_hint: self.pout_hint,
            shy_hint: self.shy_hint,
            wake_eye_open,
            glance_cat,
            needs_full_fps,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enters_rest_after_playing_and_stretches() {
        let mut r = LunaRest::with_seed(10);
        let play_ctx = RestCtx {
            can_rest: true,
            playing_cat: true,
            cat_present: true,
            quiet_secs: 60.0,
            ..Default::default()
        };
        r.step(0.1, play_ctx);
        let rest_ctx = RestCtx {
            can_rest: true,
            playing_cat: false,
            cat_present: true,
            cat_sleeping: true,
            quiet_secs: 60.0,
            ..Default::default()
        };
        let (p, _) = r.step(0.1, rest_ctx);
        assert_eq!(p.state, LunaRestState::Resting);
        let mut saw_stretch = false;
        let mut saw_glance = false;
        for _ in 0..1000 {
            let (p, _) = r.step(0.1, rest_ctx);
            if p.stretch > 0.5 {
                saw_stretch = true;
            }
            if p.glance_cat {
                saw_glance = true;
            }
        }
        assert!(saw_stretch, "休憩中に伸びをするべき");
        assert!(saw_glance, "休憩中にこむぎをちらっと見るべき");
    }

    #[test]
    fn dark_night_dozes_nods_sleeps_and_wakes_on_busy() {
        let mut r = LunaRest::with_seed(77);
        let ctx = RestCtx {
            can_rest: true,
            cat_present: true,
            cat_sleeping: true,
            sleepy_hours: true,
            room_dark: true,
            quiet_secs: 60.0,
            ..Default::default()
        };
        let mut saw_doze = false;
        let mut saw_nod = false;
        let mut saw_sleep = false;
        for _ in 0..4000 {
            let (p, evs) = r.step(0.1, ctx);
            if p.state == LunaRestState::Dozing {
                saw_doze = true;
            }
            if evs.contains(&RestEvent::DozeNod) {
                saw_nod = true;
            }
            if p.state == LunaRestState::Sleeping {
                saw_sleep = true;
                break;
            }
        }
        assert!(saw_doze && saw_nod && saw_sleep);
        for _ in 0..40 {
            r.step(0.1, ctx);
        }
        let (w, evs) = r.step(
            0.1,
            RestCtx {
                busy: true,
                ..ctx
            },
        );
        assert_eq!(w.state, LunaRestState::WakingUp);
        assert!(evs.contains(&RestEvent::WokenFromSleep));
        assert!(r.has_sleepy_afterglow());
    }

    #[test]
    fn busy_during_play_triggers_busted() {
        let mut r = LunaRest::with_seed(3);
        r.step(
            0.1,
            RestCtx {
                can_rest: true,
                playing_cat: true,
                cat_present: true,
                ..Default::default()
            },
        );
        let (p, evs) = r.step(
            0.1,
            RestCtx {
                busy: true,
                ..Default::default()
            },
        );
        assert_eq!(p.state, LunaRestState::Busted);
        assert!(evs.contains(&RestEvent::CaughtPlaying));
    }

    #[test]
    fn late_evening_gradually_builds_sleepiness() {
        let mut r = LunaRest::with_seed(101);
        let ctx = RestCtx {
            can_rest: true,
            late_evening: true,
            quiet_secs: 600.0,
            ..RestCtx::default()
        };
        let mut saw_dozing = false;
        for _ in 0..3000 {
            let (pose, _) = r.step(0.1, ctx);
            if pose.state == LunaRestState::Dozing {
                saw_dozing = true;
                break;
            }
        }
        assert!(saw_dozing, "23時以降の静かな待機でじわじわうたた寝へ移るべき");
    }
}
