//! r11: 窓の左上に重ねる小さな確かめ用の板（自前。純粋。箱でテスト）。
//! 物理のオン/オフ、揺れの大きさ（振り子の速さの合計）の棒と直近の推移、キーの案内を、3x5 の小さな字で 0RGB の画素に描く。
//! 日本語の説明は窓の題（`title`）に出す。物理の計算そのものには触らない（`L2dModel` の公開の関数から読んだ値を受け取るだけ）。

use std::collections::VecDeque;

/// 板に出す値。
#[derive(Debug, Clone, Default)]
pub struct PanelInfo {
    /// physics3.json があるか
    pub physics_present: bool,
    pub physics_on: bool,
    /// 揺れの大きさ（公開版では物理計算未同梱のため 0.0）
    pub sway: f32,
    /// 直前のコマの物理の計算の時間（µs）
    pub physics_us: u128,
    /// 声の作り手の様子（窓の題に出す。日本語でよい）
    pub voice: Option<String>,
    /// 直近の誤り（窓の題に短く出す）
    pub error: Option<String>,
}

/// キーの働き。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// P: 物理を入れる/切る
    TogglePhysics,
    /// R: 振り子を並べ直す
    ResetPhysics,
    /// H: 板を出す/隠す
    TogglePanel,
}

pub const KEY_HELP: &str = "P:物理 R:振り子を戻す H:板 Esc:終わる";

pub struct Panel {
    pub visible: bool,
    history: VecDeque<f32>,
    cap: usize,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            visible: true,
            history: VecDeque::new(),
            cap: 64,
        }
    }
}

/// 揺れを 0〜1 に写す（対数。1e-3 以下は 0、1e2 以上は 1）。
pub fn sway_level(s: f32) -> f32 {
    if !s.is_finite() || s <= 1e-3 {
        return 0.0;
    }
    ((s.log10() + 3.0) / 5.0).clamp(0.0, 1.0)
}

// 3x5 の字（各行 3 ビット、上から）
fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 1, 1],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 6, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '.' => [0, 0, 0, 0, 2],
        ':' => [0, 2, 0, 2, 0],
        '-' => [0, 0, 7, 0, 0],
        '/' => [1, 1, 2, 4, 4],
        _ => [0; 5],
    }
}

/// 描く先の画素（0RGB、幅 w・高さ h）。
pub struct Px<'a> {
    pub buf: &'a mut [u32],
    pub w: usize,
    pub h: usize,
}

fn fill(px: &mut Px, x0: usize, y0: usize, ww: usize, hh: usize, c: u32) {
    let (w, h) = (px.w, px.h);
    let buf = &mut *px.buf;
    for y in y0..(y0 + hh).min(h) {
        for x in x0..(x0 + ww).min(w) {
            buf[y * w + x] = c;
        }
    }
}

/// 背景を暗くする（板の下が少し見えるように半分の明るさ）。
fn shade(px: &mut Px, x0: usize, y0: usize, ww: usize, hh: usize) {
    let (w, h) = (px.w, px.h);
    let buf = &mut *px.buf;
    for y in y0..(y0 + hh).min(h) {
        for x in x0..(x0 + ww).min(w) {
            let p = buf[y * w + x];
            buf[y * w + x] = ((p >> 2) & 0x003F_3F3F) + 0x0010_1418;
        }
    }
}

/// 字を描く（`s` は 1 画素の大きさ）。戻り値は描いた幅。
pub fn draw_text(px: &mut Px, x0: usize, y0: usize, text: &str, s: usize, c: u32) -> usize {
    let mut x = x0;
    for ch in text.chars() {
        let g = glyph(ch);
        for (row, bits) in g.iter().enumerate() {
            for col in 0..3 {
                if bits & (4 >> col) != 0 {
                    fill(px, x + col * s, y0 + row * s, s, s, c);
                }
            }
        }
        x += 4 * s;
    }
    x - x0
}

/// r108: ポモドーロの段（画面の下の帯と残り時間の色）
pub use desk_companion_proto::look::{TimerKind, TimerView};

/// 始まった直後に大きく出す秒
pub const TIMER_POP_S: u32 = 3;

/// r108: ポモドーロを画素の下の端に描く。残りの帯（段の色）と、右下に残り時間「MM:SS」と回の点。
/// 段が始まって `TIMER_POP_S` 秒は字を 2 倍にする（始まったのがわかるように）。下の端より上には描かない
pub fn draw_timer(buf: &mut [u32], w: usize, h: usize, v: &TimerView) {
    if buf.len() < w * h || w < 40 || h < 40 {
        return;
    }
    let px = &mut Px { buf, w, h };
    let s = (w / 160).clamp(2, 6);
    let m = 3 * s;
    let bar_h = 3 * s;
    let bar_y = h.saturating_sub(m + bar_h);
    let bar_w = w.saturating_sub(2 * m);
    let col = v.kind.color();
    shade(px, m, bar_y, bar_w, bar_h);
    let fw = ((bar_w as f32) * v.left.clamp(0.0, 1.0)).round() as usize;
    fill(px, m, bar_y, fw, bar_h, col);
    // 残り時間と回の点（右下、帯の上）
    let t1 = (w / 100).clamp(3, 8);
    let ts = if v.secs_in < TIMER_POP_S { 2 * t1 } else { t1 };
    let text = format!("{:02}:{:02}", v.secs_left / 60, v.secs_left % 60);
    let tw = text.chars().count() * 4 * ts - ts;
    let dots = v.cycles.clamp(1, 8) as usize;
    let dot = 3 * s;
    let dots_w = dots * (dot + s);
    let pad = s;
    let bw = pad + dots_w + 2 * s + tw + pad;
    let bh = pad + 5 * ts + pad;
    let bx = w.saturating_sub(m + bw);
    let Some(by) = bar_y.checked_sub(s + bh) else {
        return;
    };
    shade(px, bx, by, bw, bh);
    let dy = by + pad + (5 * ts).saturating_sub(dot) / 2;
    for i in 0..dots {
        let x = bx + pad + i * (dot + s);
        let on = (i as u32) < v.round;
        if on {
            fill(px, x, dy, dot, dot, col);
        } else {
            fill(px, x, dy, dot, dot, GREY);
        }
    }
    draw_text(px, bx + pad + dots_w + 2 * s, by + pad, &text, ts, WHITE);
}

const WHITE: u32 = 0x00F0_F0F0;
const GREEN: u32 = 0x0040_D070;
const GREY: u32 = 0x0080_8080;
const ORANGE: u32 = 0x00F0_A040;

impl Panel {
    /// 揺れの推移に 1 つ足す（毎コマ）。
    pub fn push(&mut self, sway: f32) {
        if self.history.len() == self.cap {
            self.history.pop_front();
        }
        self.history.push_back(sway);
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// 板の大きさ（幅, 高さ）。
    pub fn size(scale: usize) -> (usize, usize) {
        (40 * scale + 8, 31 * scale + 8)
    }

    /// 0RGB の画素（幅 w・高さ h）の左上に描く。隠しているときは何もしない。
    pub fn draw(&self, buf: &mut [u32], w: usize, h: usize, info: &PanelInfo) {
        if !self.visible || buf.len() < w * h || w == 0 || h == 0 {
            return;
        }
        let px = &mut Px { buf, w, h };
        let s = if w >= 360 { 2 } else { 1 };
        let (pw, ph) = Self::size(s);
        let (x0, y0) = (4usize, 4usize);
        shade(px, x0, y0, pw, ph);
        let (lx, mut ly) = (x0 + 4, y0 + 4);
        // 1 行目: 物理の状態
        let (label, col) = match (info.physics_present, info.physics_on) {
            (false, _) => ("PHYS NONE", GREY),
            (true, true) => ("PHYS ON", GREEN),
            (true, false) => ("PHYS OFF", ORANGE),
        };
        fill(px, lx, ly, 3 * s, 5 * s, col);
        draw_text(px, lx + 5 * s, ly, label, s, WHITE);
        ly += 7 * s;
        // 2 行目: 揺れの数と棒
        let lvl = sway_level(info.sway);
        let n = draw_text(
            px,
            lx,
            ly,
            &format!("SWAY {:.3}", info.sway.max(0.0)),
            s,
            WHITE,
        );
        let bar_x = lx + n + s;
        let bar_w = (x0 + pw).saturating_sub(bar_x + 4);
        fill(px, bar_x, ly, bar_w, 5 * s, 0x0030_3030);
        fill(
            px,
            bar_x,
            ly,
            (bar_w as f32 * lvl).round() as usize,
            5 * s,
            if info.physics_on { GREEN } else { GREY },
        );
        ly += 7 * s;
        // 3 行目: 直近の推移（対数）
        let gw = pw - 8;
        let gh = 8 * s;
        fill(px, lx, ly, gw, gh, 0x0020_2020);
        let n = self.history.len().max(1);
        for (i, v) in self.history.iter().enumerate() {
            let x = lx + i * gw / n.max(self.cap);
            let hh = ((sway_level(*v) * gh as f32).round() as usize).min(gh);
            fill(px, x, ly + gh - hh, (gw / self.cap).max(1), hh, GREEN);
        }
        ly += gh + 2 * s;
        // 4 行目: キー
        draw_text(px, lx, ly, "P R H ESC", s, GREY);
    }
}

/// 窓で押されたキー（押した瞬間だけ。押し続けても繰り返さない）。
pub fn read_keys(w: &minifb::Window) -> Vec<KeyAction> {
    use minifb::{Key, KeyRepeat};
    let mut v = Vec::new();
    if w.is_key_pressed(Key::P, KeyRepeat::No) {
        v.push(KeyAction::TogglePhysics);
    }
    if w.is_key_pressed(Key::R, KeyRepeat::No) {
        v.push(KeyAction::ResetPhysics);
    }
    if w.is_key_pressed(Key::H, KeyRepeat::No) {
        v.push(KeyAction::TogglePanel);
    }
    v
}

/// 確かめ用の「押したことにする」並び（例 `P@1500,R@3000,H@4000`。ms は窓を開いてからの時刻）。読めない項目は飛ばす。
pub fn parse_key_script(s: &str) -> Vec<(u64, KeyAction)> {
    let mut v: Vec<(u64, KeyAction)> = s
        .split(',')
        .filter_map(|it| {
            let (k, t) = it.trim().split_once('@')?;
            let a = match k.trim().to_ascii_uppercase().as_str() {
                "P" => KeyAction::TogglePhysics,
                "R" => KeyAction::ResetPhysics,
                "H" => KeyAction::TogglePanel,
                _ => return None,
            };
            Some((t.trim().parse().ok()?, a))
        })
        .collect();
    v.sort_by_key(|x| x.0);
    v
}

/// キーの働きを当て、記録用の一言を返す。
pub fn apply(a: KeyAction, model: &mut crate::model::L2dModel, panel: &mut Panel) -> String {
    match a {
        KeyAction::TogglePhysics => {
            let on = !model.physics_enabled();
            model.set_physics(on);
            format!(
                "キー P: 物理 {}",
                if model.physics_enabled() {
                    "ON"
                } else {
                    "なし（公開版では Live2D 物理演算は同梱していません）"
                }
            )
        }
        KeyAction::ResetPhysics => {
            model.reset_physics();
            "キー R: 振り子を並べ直した".into()
        }
        KeyAction::TogglePanel => {
            panel.visible = !panel.visible;
            format!(
                "キー H: 板を{}",
                if panel.visible {
                    "出した"
                } else {
                    "隠した"
                }
            )
        }
    }
}

/// 窓の題（日本語で、物理・揺れ・声の様子・キーの案内）。
pub fn title(prefix: &str, info: &PanelInfo) -> String {
    let phys = match (info.physics_present, info.physics_on) {
        (false, _) => "物理 なし".to_string(),
        (true, true) => format!("物理 ON（{} µs）", info.physics_us),
        (true, false) => "物理 OFF".to_string(),
    };
    let mut t = format!("{prefix} | {phys} | 揺れ {:.3}", info.sway.max(0.0));
    if let Some(v) = &info.voice {
        t.push_str(&format!(" | {v}"));
    }
    if let Some(e) = &info.error {
        let short: String = e.chars().take(40).collect();
        t.push_str(&format!(" | 誤り: {short}"));
    }
    t.push_str(&format!(" | {KEY_HELP}"));
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(on: bool, sway: f32) -> PanelInfo {
        PanelInfo {
            physics_present: true,
            physics_on: on,
            sway,
            physics_us: 12,
            voice: Some("Irodori 待機".into()),
            error: None,
        }
    }

    #[test]
    fn draws_only_in_the_corner_and_hides() {
        let (w, h) = (400, 500);
        let bg = 0x00EE_F2F7;
        let mut p = Panel::default();
        for k in 0..100 {
            p.push(k as f32 * 0.01);
        }
        assert_eq!(p.history_len(), 64);
        let mut buf = vec![bg; w * h];
        p.draw(&mut buf, w, h, &info(true, 0.5));
        let (pw, ph) = Panel::size(2);
        let changed: Vec<usize> = (0..w * h).filter(|&i| buf[i] != bg).collect();
        assert!(!changed.is_empty());
        assert!(changed.iter().all(|&i| i % w < 4 + pw && i / w < 4 + ph));
        assert!(buf.contains(&GREEN));
        let mut off = vec![bg; w * h];
        p.draw(&mut off, w, h, &info(false, 0.5));
        assert!(off.contains(&ORANGE));
        assert_ne!(buf, off);
        p.visible = false;
        let mut hidden = vec![bg; w * h];
        p.draw(&mut hidden, w, h, &info(true, 0.5));
        assert!(hidden.iter().all(|&x| x == bg));
        // 小さな窓・壊れた大きさでも落ちない
        let mut tiny = vec![bg; 20 * 10];
        Panel::default().draw(&mut tiny, 20, 10, &info(true, f32::NAN));
        Panel::default().draw(&mut tiny, 400, 500, &info(true, 1.0));
    }

    #[test]
    fn sway_scale_and_title() {
        assert_eq!(sway_level(0.0), 0.0);
        assert_eq!(sway_level(f32::NAN), 0.0);
        assert!((sway_level(0.1) - 0.4).abs() < 1e-5);
        assert_eq!(sway_level(1e6), 1.0);
        let t = title("desk-companion r11", &info(true, 0.25));
        assert!(
            t.contains("物理 ON")
                && t.contains("揺れ 0.250")
                && t.contains("Irodori 待機")
                && t.contains("P:物理")
        );
        let t = title(
            "x",
            &PanelInfo {
                error: Some("あ".repeat(100)),
                ..PanelInfo::default()
            },
        );
        assert!(
            t.contains("物理 なし")
                && t.contains("誤り: ")
                && t.chars().filter(|c| *c == 'あ').count() == 40
        );
    }

    #[test]
    fn key_script_is_read_in_time_order() {
        let v = parse_key_script("R@3000, p@1500,H@4000,X@10,P@oops");
        assert_eq!(
            v,
            vec![
                (1500, KeyAction::TogglePhysics),
                (3000, KeyAction::ResetPhysics),
                (4000, KeyAction::TogglePanel)
            ]
        );
        assert!(parse_key_script("").is_empty());
    }

    #[test]
    fn timer_draws_only_along_the_bottom_and_shows_the_left_part_in_the_stage_color() {
        let (w, h) = (480usize, 640usize);
        let mut buf = vec![0x00FF_FFFFu32; w * h];
        let v = TimerView {
            kind: TimerKind::Work,
            left: 0.5,
            secs_left: 750,
            secs_in: 750,
            round: 2,
            cycles: 4,
        };
        draw_timer(&mut buf, w, h, &v);
        let changed: Vec<usize> = (0..w * h).filter(|&i| buf[i] != 0x00FF_FFFF).collect();
        assert!(!changed.is_empty());
        // 下の 1/8 より上は触らない
        assert!(changed.iter().all(|&i| i / w > h * 7 / 8), "drew too high");
        // 帯: 左の端は段の色、右の端は塗らない（暗くするだけ）
        let s = (w / 160).clamp(2, 6);
        let y = h - 3 * s - 1;
        assert_eq!(buf[y * w + 3 * s], TimerKind::Work.color());
        assert_ne!(buf[y * w + w - 3 * s - 1], TimerKind::Work.color());
        // 始まった直後は字が大きい（描く画素が増える）
        let mut big = vec![0x00FF_FFFFu32; w * h];
        draw_timer(&mut big, w, h, &TimerView { secs_in: 1, ..v });
        let n_big = big.iter().filter(|&&p| p == WHITE).count();
        let n = buf.iter().filter(|&&p| p == WHITE).count();
        assert!(n_big > n * 3, "{n_big} vs {n}");
        // 小さすぎる画素には描かない
        let mut tiny = vec![0u32; 30 * 30];
        draw_timer(&mut tiny, 30, 30, &v);
        assert!(tiny.iter().all(|&p| p == 0));
    }

    #[test]
    fn every_letter_has_a_glyph() {
        for c in "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ.:-/".chars() {
            assert_ne!(glyph(c), [0; 5], "{c}");
        }
        assert_eq!(glyph(' '), [0; 5]);
        let mut b = vec![0u32; 40 * 10];
        assert_eq!(
            draw_text(
                &mut Px {
                    buf: &mut b,
                    w: 40,
                    h: 10
                },
                0,
                0,
                "AB",
                1,
                WHITE
            ),
            8
        );
        assert_eq!(b.iter().filter(|&&x| x == WHITE).count(), 10 + 10);
    }
}
