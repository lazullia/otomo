use std::collections::VecDeque;

use desk_companion_proto::look::{Emotion, LunaRestState};

pub const HEAD_Y: f32 = 0.45;
pub const HEAD_X: (f32, f32) = (0.15, 0.85);
pub const TAP_MAX_MS: u64 = 400;
pub const TAP_MAX_MOVE: f32 = 0.03;
pub const PAT_MIN_TURNS: u32 = 2;
pub const PAT_MIN_TRAVEL: f32 = 0.12;
pub const TURN_MIN_SPAN: f32 = 0.02;
pub const POKE_TAPS: usize = 3;
pub const POKE_TAP_WINDOW_MS: u64 = 3_000;
pub const ANNOYED_WINDOW_MS: u64 = 60_000;
pub const ANNOYED_AFTER: usize = 2;
pub const PAT_ENOUGH_WINDOW_MS: u64 = 120_000;
pub const PAT_ENOUGH_AFTER: usize = 3;
pub const SAY_GAP_MS: u64 = 4_000;
pub const MAX_POINTS: usize = 256;

pub const PAT_LINES: &[&str] = &[
    "…なに、急に。別にいいけど。",
    "髪、崩れるんだけど。…まあ、少しなら。",
    "…そういうので機嫌は取れないからね。",
    "ふん。気が済んだら言って。",
];
pub const PAT_ENOUGH_LINES: &[&str] = &[
    "はいはい、もう十分。作業に戻って。",
    "…なですぎ。私は猫じゃないんだけど。",
];
pub const POKE_LINES: &[&str] = &[
    "…なに？用があるなら言って。",
    "ちょっと、つつかないで。",
    "くすぐったいんだけど。",
];
pub const ANNOYED_LINES: &[&str] = &[
    "…しつこいんだけど。",
    "あのね、何回つつくの。",
    "…もう、しつこい。怒るよ。",
];
pub const SLEEP_PAT_LINES: &[&str] = &[
    "…ん、なに。ちょっと目を閉じてただけ。",
    "…寝てないってば。",
];
pub const SLEEP_POKE_LINES: &[&str] = &[
    "…っ、起こさないでよ。寝てないけど。",
    "…なに、急に。起きてるよ。",
];
pub const PLAY_PAT_LINES: &[&str] = &[
    "ちょ、今手が離せないんだけど。",
    "…別に遊んでたわけじゃないから。",
];
pub const PLAY_POKE_LINES: &[&str] = &[
    "ちょっと、今いいところだったのに。",
    "…なに、気が散るんだけど。",
];
pub const REST_PAT_LINES: &[&str] = &[
    "しっ、静かに。やっと落ち着いたんだから。",
    "…今、ひと息ついてるところなんだけど。",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    Tap,
    Pat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pat,
    PatEnough,
    Poke,
    Annoyed,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Pat => "なでる",
            Kind::PatEnough => "なですぎ",
            Kind::Poke => "つつく",
            Kind::Annoyed => "つつきすぎ",
        }
    }

    pub fn lines(self) -> &'static [&'static str] {
        match self {
            Kind::Pat => PAT_LINES,
            Kind::PatEnough => PAT_ENOUGH_LINES,
            Kind::Poke => POKE_LINES,
            Kind::Annoyed => ANNOYED_LINES,
        }
    }

    pub fn feeling(self) -> Emotion {
        match self {
            Kind::Pat | Kind::PatEnough => Emotion::Shy,
            Kind::Poke => Emotion::Surprised,
            Kind::Annoyed => Emotion::Troubled,
        }
    }

    fn slot(self) -> usize {
        match self {
            Kind::Pat => 0,
            Kind::PatEnough => 1,
            Kind::Poke => 2,
            Kind::Annoyed => 3,
        }
    }
}

pub fn all_lines() -> impl Iterator<Item = &'static str> {
    [Kind::Pat, Kind::PatEnough, Kind::Poke, Kind::Annoyed]
        .into_iter()
        .flat_map(|k| k.lines().iter().copied())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reaction {
    pub kind: Kind,
    pub text: &'static str,
    pub feeling: Emotion,
}

#[derive(Debug, Clone, Default)]
pub struct Stroke {
    start: Option<(f32, f32, u64)>,
    last: (f32, f32, u64),
    max_dist: f32,
    travel: f32,
    dir: i8,
    anchor: f32,
    turns: u32,
    points: usize,
}

impl Stroke {
    pub fn push(&mut self, x: f32, y: f32, t: u64) {
        if self.points >= MAX_POINTS {
            self.last.2 = self.last.2.max(t);
            return;
        }
        self.points += 1;
        let Some((sx, sy, _)) = self.start else {
            self.start = Some((x, y, t));
            self.last = (x, y, t);
            self.anchor = x;
            return;
        };
        let (lx, _, _) = self.last;
        self.travel += (x - lx).abs();
        self.max_dist = self.max_dist.max((x - sx).hypot(y - sy));
        let d = x - self.anchor;
        if d.abs() >= TURN_MIN_SPAN {
            let dir = if d > 0.0 { 1 } else { -1 };
            if self.dir != 0 && dir != self.dir {
                self.turns += 1;
            }
            self.dir = dir;
            self.anchor = x;
        } else if self.dir != 0 && (x - self.anchor) * self.dir as f32 > 0.0 {
            self.anchor = x;
        }
        self.last = (x, y, t);
    }

    pub fn started(&self) -> bool {
        self.start.is_some()
    }

    pub fn start_pos(&self) -> Option<(f32, f32)> {
        self.start.map(|(x, y, _)| (x, y))
    }

    pub fn is_stroke(&self) -> bool {
        self.started() && self.travel >= 0.04
    }

    pub fn turns(&self) -> u32 {
        self.turns
    }

    pub fn travel(&self) -> f32 {
        self.travel
    }

    pub fn ms(&self) -> u64 {
        self.start.map_or(0, |(_, _, t)| self.last.2.saturating_sub(t))
    }

    fn on_head(&self) -> bool {
        self.start
            .is_some_and(|(x, y, _)| y <= HEAD_Y && (HEAD_X.0..=HEAD_X.1).contains(&x))
    }

    pub fn is_pat(&self) -> bool {
        self.on_head() && self.turns >= PAT_MIN_TURNS && self.travel >= PAT_MIN_TRAVEL
    }

    pub fn is_tap(&self) -> bool {
        self.started() && self.ms() <= TAP_MAX_MS && self.max_dist <= TAP_MAX_MOVE
    }

    pub fn finish(&self) -> Option<Gesture> {
        if self.is_pat() {
            Some(Gesture::Pat)
        } else if self.is_tap() {
            Some(Gesture::Tap)
        } else {
            None
        }
    }
}

pub fn picture_point(
    (mx, my): (f32, f32),
    (ww, wh): (usize, usize),
    (cw, ch): (usize, usize),
) -> Option<(f32, f32)> {
    if ww == 0 || wh == 0 || cw == 0 || ch == 0 {
        return None;
    }
    let (ww, wh, cw, ch) = (ww as f32, wh as f32, cw as f32, ch as f32);
    let sc = (ww / cw).min(wh / ch);
    let (w, h) = (cw * sc, ch * sc);
    let x = (mx - (ww - w) / 2.0) / w;
    let y = (my - (wh - h) / 2.0) / h;
    ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some((x, y))
}

pub fn parse_points(body: &str) -> Stroke {
    let mut s = Stroke::default();
    for p in body.split(';').take(MAX_POINTS * 4) {
        let mut it = p.split(',').map(|v| v.trim());
        let (Some(x), Some(y), Some(t)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        let (Ok(x), Ok(y), Ok(t)) = (x.parse::<f32>(), y.parse::<f32>(), t.parse::<u64>()) else {
            continue;
        };
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            continue;
        }
        s.push(x, y, t);
    }
    s
}

#[derive(Debug, Default)]
pub struct Pointer {
    stroke: Option<Stroke>,
    pat_sent: bool,
}

impl Pointer {
    pub fn update(&mut self, down: bool, pos: Option<(f32, f32)>, now: u64) -> Option<Gesture> {
        if down {
            let s = self.stroke.get_or_insert_with(Stroke::default);
            if let Some((x, y)) = pos {
                s.push(x, y, now);
            }
            if !self.pat_sent && s.is_pat() {
                self.pat_sent = true;
                return Some(Gesture::Pat);
            }
            return None;
        }
        let s = self.stroke.take()?;
        let sent = std::mem::take(&mut self.pat_sent);
        if sent {
            return None;
        }
        let mut s = s;
        if let Some((x, y)) = pos.filter(|_| s.started()) {
            s.push(x, y, now);
        }
        s.finish()
    }
}

#[derive(Debug, Default)]
pub struct Touch {
    taps: VecDeque<u64>,
    pokes: VecDeque<u64>,
    pats: VecDeque<u64>,
    last_say: Option<u64>,
    next: [usize; 4],
    pub said: u32,
}

impl Touch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on(&mut self, g: Gesture, now: u64) -> Option<Reaction> {
        let quiet = self.last_say.is_some_and(|t| now < t + SAY_GAP_MS);
        let kind = match g {
            Gesture::Tap => {
                self.taps.push_back(now);
                prune(&mut self.taps, now, POKE_TAP_WINDOW_MS);
                if quiet || self.taps.len() < POKE_TAPS {
                    return None;
                }
                self.taps.clear();
                self.pokes.push_back(now);
                prune(&mut self.pokes, now, ANNOYED_WINDOW_MS);
                if self.pokes.len() >= ANNOYED_AFTER {
                    Kind::Annoyed
                } else {
                    Kind::Poke
                }
            }
            Gesture::Pat => {
                if quiet {
                    return None;
                }
                self.pats.push_back(now);
                prune(&mut self.pats, now, PAT_ENOUGH_WINDOW_MS);
                if self.pats.len() >= PAT_ENOUGH_AFTER {
                    Kind::PatEnough
                } else {
                    Kind::Pat
                }
            }
        };
        let lines = kind.lines();
        let n = &mut self.next[kind.slot()];
        let text = lines[*n % lines.len()];
        *n += 1;
        self.last_say = Some(now);
        self.said += 1;
        Some(Reaction {
            kind,
            text,
            feeling: kind.feeling(),
        })
    }

    /// 居眠り・休憩・猫じゃらし遊び中に合わせた反応へ差し替える。
    pub fn on_with_context(
        &mut self,
        g: Gesture,
        now: u64,
        rest: LunaRestState,
        playing_cat: bool,
    ) -> Option<Reaction> {
        let mut r = self.on(g, now)?;
        let idx = self.said.saturating_sub(1) as usize;
        let pick = |lines: &'static [&'static str]| lines[idx % lines.len()];
        match (playing_cat, rest, r.kind) {
            (_, LunaRestState::Sleeping | LunaRestState::Dozing, Kind::Pat) => {
                r.text = pick(SLEEP_PAT_LINES);
                r.feeling = Emotion::Sleepy;
            }
            (_, LunaRestState::Sleeping | LunaRestState::Dozing, Kind::Poke) => {
                r.text = pick(SLEEP_POKE_LINES);
                r.feeling = Emotion::Sleepy;
            }
            (true, _, Kind::Pat) => {
                r.text = pick(PLAY_PAT_LINES);
                r.feeling = Emotion::Shy;
            }
            (true, _, Kind::Poke) => {
                r.text = pick(PLAY_POKE_LINES);
                r.feeling = Emotion::Surprised;
            }
            (false, LunaRestState::Resting, Kind::Pat) => {
                r.text = pick(REST_PAT_LINES);
                r.feeling = Emotion::Shy;
            }
            _ => {}
        }
        Some(r)
    }
}

fn prune(q: &mut VecDeque<u64>, now: u64, keep_ms: u64) {
    while q.front().is_some_and(|&t| now >= t + keep_ms) {
        q.pop_front();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rub(s: &mut Stroke, y: f32, swings: u32, t0: u64) -> u64 {
        let mut t = t0;
        for i in 0..=swings * 4 {
            let phase = (i % 4) as f32;
            let x = 0.5 + match phase as u32 {
                0 => 0.0,
                1 => 0.06,
                2 => 0.0,
                _ => -0.06,
            };
            s.push(x, y, t);
            t += 40;
        }
        t
    }

    #[test]
    fn rubbing_the_head_is_a_pat() {
        let mut s = Stroke::default();
        rub(&mut s, 0.2, 3, 0);
        assert!(s.turns() >= PAT_MIN_TURNS, "{}", s.turns());
        assert!(s.travel() >= PAT_MIN_TRAVEL);
        assert_eq!(s.finish(), Some(Gesture::Pat));
    }

    #[test]
    fn rubbing_below_the_head_is_not_a_pat() {
        let mut s = Stroke::default();
        rub(&mut s, 0.7, 3, 0);
        assert!(!s.is_pat());
        assert_eq!(s.finish(), None);
        let mut side = Stroke::default();
        for (i, x) in [0.05, 0.1, 0.05, 0.1, 0.05].into_iter().enumerate() {
            side.push(x, 0.2, i as u64 * 40);
        }
        assert!(!side.is_pat(), "頭の横の外");
    }

    #[test]
    fn one_way_drag_is_not_a_pat() {
        let mut s = Stroke::default();
        for i in 0..20 {
            s.push(0.2 + i as f32 * 0.03, 0.2, i * 30);
        }
        assert_eq!(s.turns(), 0);
        assert_eq!(s.finish(), None);
    }

    #[test]
    fn jitter_does_not_count_as_turns() {
        let mut s = Stroke::default();
        for i in 0..30 {
            let x = 0.5 + if i % 2 == 0 { 0.005 } else { -0.005 };
            s.push(x, 0.2, i * 10);
        }
        assert_eq!(s.turns(), 0);
    }

    #[test]
    fn short_still_press_is_a_tap() {
        let mut s = Stroke::default();
        s.push(0.5, 0.5, 1_000);
        s.push(0.505, 0.5, 1_120);
        assert_eq!(s.finish(), Some(Gesture::Tap));
        let mut long = Stroke::default();
        long.push(0.5, 0.5, 0);
        long.push(0.5, 0.5, 900);
        assert_eq!(long.finish(), None, "長押しはつつくに数えない");
    }

    #[test]
    fn pointer_fires_pat_once_while_held_and_tap_on_release() {
        let mut p = Pointer::default();
        let mut got = Vec::new();
        let mut t = 0;
        for i in 0..=16 {
            let x = 0.5 + [0.0, 0.06, 0.0, -0.06][i % 4];
            if let Some(g) = p.update(true, Some((x, 0.2)), t) {
                got.push(g);
            }
            t += 40;
        }
        assert_eq!(got, vec![Gesture::Pat]);
        assert_eq!(p.update(false, Some((0.5, 0.2)), t), None, "離したときに数え直さない");
        assert_eq!(p.update(true, Some((0.5, 0.6)), 5_000), None);
        assert_eq!(p.update(false, Some((0.5, 0.6)), 5_100), Some(Gesture::Tap));
        assert_eq!(p.update(false, None, 5_200), None);
        assert_eq!(p.update(true, None, 6_000), None);
        assert_eq!(p.update(false, None, 6_100), None, "位置が分からなければ何もしない");
    }

    #[test]
    fn three_quick_taps_poke_and_more_get_annoyed() {
        let mut t = Touch::new();
        assert_eq!(t.on(Gesture::Tap, 0), None);
        assert_eq!(t.on(Gesture::Tap, 300), None);
        let r = t.on(Gesture::Tap, 600).unwrap();
        assert_eq!((r.kind, r.text), (Kind::Poke, POKE_LINES[0]));
        assert_eq!(r.feeling, Emotion::Surprised);
        for at in [700, 900, 1_100, 1_300] {
            assert_eq!(t.on(Gesture::Tap, at), None, "言ったばかり");
        }
        t.on(Gesture::Tap, 4_700);
        t.on(Gesture::Tap, 4_800);
        let r = t.on(Gesture::Tap, 4_900).unwrap();
        assert_eq!((r.kind, r.text), (Kind::Annoyed, ANNOYED_LINES[0]));
        assert_eq!(r.text, "…しつこいんだけど。");
        assert_eq!(r.feeling, Emotion::Troubled);
        t.on(Gesture::Tap, 9_000);
        t.on(Gesture::Tap, 9_100);
        let r = t.on(Gesture::Tap, 9_200).unwrap();
        assert_eq!((r.kind, r.text), (Kind::Annoyed, ANNOYED_LINES[1]));
        assert_eq!(t.said, 3);
    }

    #[test]
    fn slow_taps_do_not_poke() {
        let mut t = Touch::new();
        for at in [0, 2_000, 4_000, 6_000, 8_000] {
            assert_eq!(t.on(Gesture::Tap, at), None);
        }
    }

    #[test]
    fn pokes_calm_down_after_a_while() {
        let mut t = Touch::new();
        let poke = |t: &mut Touch, at: u64| {
            t.on(Gesture::Tap, at);
            t.on(Gesture::Tap, at + 100);
            t.on(Gesture::Tap, at + 200).map(|r| r.kind)
        };
        assert_eq!(poke(&mut t, 0), Some(Kind::Poke));
        assert_eq!(poke(&mut t, ANNOYED_WINDOW_MS + 1_000), Some(Kind::Poke));
    }

    #[test]
    fn pats_are_shy_then_enough() {
        let mut t = Touch::new();
        let r = t.on(Gesture::Pat, 0).unwrap();
        assert_eq!((r.kind, r.text, r.feeling), (Kind::Pat, PAT_LINES[0], Emotion::Shy));
        assert_eq!(t.on(Gesture::Pat, 1_000), None, "言ったばかり");
        assert_eq!(t.on(Gesture::Pat, 5_000).unwrap().text, PAT_LINES[1]);
        let r = t.on(Gesture::Pat, 10_000).unwrap();
        assert_eq!(r.kind, Kind::PatEnough);
        assert_eq!(
            t.on(Gesture::Pat, 10_000 + PAT_ENOUGH_WINDOW_MS + SAY_GAP_MS).unwrap().kind,
            Kind::Pat
        );
    }

    #[test]
    fn lines_rotate_without_repeating_back_to_back() {
        let mut t = Touch::new();
        let mut seen = Vec::new();
        for i in 0..PAT_LINES.len() as u64 {
            let at = i * (PAT_ENOUGH_WINDOW_MS + SAY_GAP_MS);
            seen.push(t.on(Gesture::Pat, at).unwrap().text);
        }
        assert_eq!(seen, PAT_LINES.to_vec());
    }

    #[test]
    fn lines_keep_luna_short_and_hide_fondness() {
        for l in all_lines() {
            assert!(l.chars().count() <= 24, "{l}");
            for w in ["好き", "嬉しい", "ありがとう", "大好き"] {
                assert!(!l.contains(w), "好意は口に出さない: {l}");
            }
        }
        assert!(ANNOYED_LINES.iter().any(|l| l.contains("しつこい")));
        assert_eq!(all_lines().count(), 12);
    }

    #[test]
    fn window_points_follow_the_letterboxed_picture() {
        let pic = (400, 500);
        assert_eq!(picture_point((200.0, 100.0), (400, 500), pic), Some((0.5, 0.2)));
        assert_eq!(picture_point((400.0, 100.0), (800, 500), pic), Some((0.5, 0.2)), "横に広げた窓");
        assert_eq!(picture_point((100.0, 100.0), (800, 500), pic), None, "左の余白は絵の外");
        assert_eq!(picture_point((200.0, 350.0), (400, 1000), pic), Some((0.5, 0.2)), "縦に広げた窓");
        assert_eq!(picture_point((200.0, 100.0), (400, 1000), pic), None, "上の余白は絵の外");
        let (x, y) = picture_point((960.0, 300.0), (1920, 1080), pic).unwrap();
        assert!((x - 0.5).abs() < 1e-4 && (y - 300.0 / 1080.0).abs() < 1e-4);
        assert_eq!(picture_point((1.0, 1.0), (0, 0), pic), None);
        assert_eq!(picture_point((1.0, 1.0), (10, 10), (0, 10)), None);
    }

    #[test]
    fn rubbing_the_head_in_a_wide_window_is_still_a_pat() {
        let mut p = Pointer::default();
        let mut got = None;
        for i in 0..=16 {
            let mx = 400.0 + [0.0, 24.0, 0.0, -24.0][i % 4];
            let pos = picture_point((mx, 100.0), (800, 500), (400, 500));
            got = got.or(p.update(true, pos, i as u64 * 40));
        }
        assert_eq!(got, Some(Gesture::Pat));
        let mut q = Pointer::default();
        let mut got = None;
        for i in 0..=16 {
            let mx = 400.0 + [0.0, 24.0, 0.0, -24.0][i % 4];
            let pos = picture_point((mx, 700.0), (400, 1000), (400, 500));
            got = got.or(q.update(true, pos, i as u64 * 40));
        }
        assert_eq!(got, None, "縦長の窓で胸のあたりをなでても頭ではない");
    }

    #[test]
    fn page_points_parse_and_bad_ones_are_skipped() {
        let s = parse_points("0.5,0.2,0;0.56,0.2,40;0.5,0.2,80;0.44,0.2,120;0.5,0.2,160;0.56,0.2,200");
        assert_eq!(s.finish(), Some(Gesture::Pat));
        let s = parse_points("0.5,0.5,0;0.5,0.5,90");
        assert_eq!(s.finish(), Some(Gesture::Tap));
        let s = parse_points("x,y,z;1.5,0.2,0;0.5;;0.5,0.5,0;0.5,0.5,50");
        assert_eq!(s.finish(), Some(Gesture::Tap));
        assert_eq!(parse_points("").finish(), None);
        let many: String = (0..1_000).map(|i| format!("0.5,0.5,{i};")).collect();
        assert_eq!(parse_points(&many).finish(), None, "長すぎる押しはつつくではない");
    }

    #[test]
    fn context_touch_reactions_for_sleep_play_and_rest() {
        let mut t = Touch::new();
        let r = t
            .on_with_context(Gesture::Pat, 0, LunaRestState::Sleeping, false)
            .unwrap();
        assert_eq!(r.feeling, Emotion::Sleepy);
        assert!(SLEEP_PAT_LINES.contains(&r.text));

        let r = t
            .on_with_context(Gesture::Pat, 5_000, LunaRestState::Awake, true)
            .unwrap();
        assert_eq!(r.feeling, Emotion::Shy);
        assert!(PLAY_PAT_LINES.contains(&r.text));
    }
}
