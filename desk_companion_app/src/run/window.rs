//! 窓を開ける（Live2D のモデル・描く場所）

use super::*;

/// 窓・2D モデル・描く板・画素・切り取り（`--features live2d` 有効時）。
#[cfg(feature = "live2d")]
pub(super) type WindowParts = (Window, L2dModel, Canvas, Vec<u32>, Framing);

/// Live2D 拡張が無効なビルド用のダミー型。
#[cfg(not(feature = "live2d"))]
pub(super) struct WindowParts;

/// 窓と 2D モデル（公式 Core）を開く。開けなければ記録して窓なしで続ける。
#[cfg(feature = "live2d")]
pub(super) fn open_window(w: &WindowCfg, log: &mut Logger) -> Option<WindowParts> {
    let loaded = match w.core.as_deref() {
        Some(c) => L2dModel::load(c, &w.model, w.shrink, w.idle.as_deref()),
        None => Err(
            "--core <Core のライブラリ> が無い（Live2D モデルは公式 Cubism Core ライブラリを --core で渡して読む）"
                .to_string(),
        ),
    };
    match loaded {
        Ok((m, rep)) => {
            log.line(format!(
                "2D モデル（公式 Core）: 読むのに {} ms、テクスチャ {} ms、足りない ID {:?}",
                rep.load_ms, rep.texture_ms, rep.missing_ids
            ));
            log.line(format!(
                "物理: {}（公開版では Live2D 物理演算は同梱しない）",
                if m.physics_enabled() { "あり" } else { "なし" }
            ));
            match Window::new("desk-companion", w.w, w.h, w.look.options()) {
                Ok(mut wnd) => {
                    wnd.set_target_fps(w.fps as usize);
                    log.line(format!(
                        "窓: 1 秒に {} 枚まで描く（静かな間は {}）",
                        w.fps,
                        match frame_rate(w.fps, w.idle_fps, true) {
                            n if n == w.fps => "落とさない".to_string(),
                            n => format!("{n} 枚"),
                        }
                    ));
                    if w.look != WindowLook::default() {
                        // 広げたときの余白は絵の背景と同じ色
                        wnd.set_background_color(237, 242, 247);
                        if let Some((x, y)) = w.look.pos {
                            wnd.set_position(x, y);
                        }
                        log.line(format!(
                            "窓の出し方（r92）: 大きさを変えられる {}・枠なし {}・いつも手前 {}・2 枚目の画面へ移る {}・位置 {}",
                            w.look.resizable,
                            w.look.borderless,
                            w.look.topmost,
                            w.look.follow_extra,
                            w.look
                                .pos
                                .map(|(x, y)| format!("{x},{y}"))
                                .unwrap_or_else(|| "既定".into())
                        ));
                    }
                    return Some((wnd, m, Canvas::new(w.w, w.h), Vec::new(), w.framing));
                }
                Err(e) => log.line(format!("窓を開けない: {e}")),
            }
        }
        Err(e) => log.line(format!("2D モデルを読めない: {e}")),
    }
    None
}

#[cfg(not(feature = "live2d"))]
pub(super) fn open_window(_w: &WindowCfg, log: &mut Logger) -> Option<WindowParts> {
    log.line(
        "Live2D 拡張が無効です（--features live2d でビルドすると有効になります）。窓なしで続けます"
            .into(),
    );
    None
}

/// 話しかけられないままこれだけたったら、たまに猫じゃらしで遊ぶ（`gesture`）
#[cfg_attr(not(feature = "live2d"), allow(dead_code))]
pub const GESTURE_BORED_MS: u64 = 10 * 60_000;

#[cfg_attr(not(feature = "live2d"), allow(dead_code))]
pub const CALM_AFTER_MS: u64 = 20_000;

#[cfg_attr(not(feature = "live2d"), allow(dead_code))]
pub(super) fn frame_rate(full: u32, calm_fps: u32, calm: bool) -> u32 {
    if calm && calm_fps > 0 {
        calm_fps.min(full)
    } else {
        full
    }
}

/// r95: 2 枚目の画面を見る状態（見る仕組み・最後に見た時刻・移す前の窓の位置）
#[cfg(feature = "live2d")]
pub(super) type FollowState = (crate::screens::Follow, u64, Option<(isize, isize)>);

/// r95: 2 秒ごとに 2 枚目の画面を見て、見えたらその真ん中へ窓を移し、消えたら元の場所へ戻す
#[cfg(feature = "live2d")]
pub(super) fn follow_step(
    follow: Option<&mut FollowState>,
    wnd: &mut Window,
    now: u64,
    log: &mut Logger,
) {
    let Some((f, at, home)) = follow.filter(|(_, at, _)| now >= *at + 2_000) else {
        return;
    };
    *at = now;
    match f.step(&crate::screens::list()) {
        Some(crate::screens::Step::Move(s)) => {
            if home.is_none() {
                *home = Some(wnd.get_position());
            }
            let (ww, wh) = wnd.get_size();
            let (x, y) = crate::screens::center_on(&s, ww as f64, wh as f64);
            wnd.set_position(x, y);
            log.line(format!(
                "2 枚目の画面（{}×{}、位置 {},{}）が見えたので窓を移した（r95）",
                s.w, s.h, s.x, s.y
            ));
        }
        Some(crate::screens::Step::Back) => {
            if let Some((x, y)) = home.take() {
                wnd.set_position(x, y);
            }
            log.line("2 枚目の画面が消えたので窓を元の場所へ戻した（r95）".to_string());
        }
        None => {}
    }
}

/// 窓の題の後ろ（前）に、今の様子を足す。r55: ラジオの一言の間は ON AIR、r20: 集中中・黙らせる、
/// r107: ポモドーロの段と残り
#[cfg_attr(not(feature = "live2d"), allow(dead_code))]
pub(super) fn title_with_status(base: String, radio_now: bool, live: Option<&LiveCfg>) -> String {
    let mut t = base;
    if radio_now {
        t = format!("● ON AIR | {t}");
    }
    if let Some(ic) = live.and_then(|l| l.inbox.as_ref()) {
        let n = ic.clock.now();
        if ic.gate.focus {
            t.push_str(" | 集中中");
        }
        if let Some(u) = ic.gate.mute_until.filter(|_| ic.gate.muted(n)) {
            t.push_str(&format!(" | 黙らせる〜{}", ic.clock.hhmm(u)));
        }
    }
    if let Some(p) = live
        .and_then(|l| l.pomodoro.as_ref())
        .filter(|p| p.running())
    {
        t.push_str(&format!(" | {}", p.status(p.clock.now())));
    }
    // r144: 声のタイマー
    if let Some(v) = live.and_then(|l| l.timer.as_ref()).filter(|v| v.running()) {
        t.push_str(&format!(" | {}", v.status(v.clock.now())));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_marks_on_air_only_while_the_radio_speaks() {
        assert_eq!(title_with_status("dc".into(), false, None), "dc");
        assert_eq!(title_with_status("dc".into(), true, None), "● ON AIR | dc");
    }

    #[test]
    fn calm_frame_rate_only_lowers() {
        assert_eq!(frame_rate(30, 15, true), 15);
        assert_eq!(frame_rate(30, 15, false), 30);
        assert_eq!(frame_rate(30, 0, true), 30);
        assert_eq!(frame_rate(10, 15, true), 10);
        assert_eq!(parse_window_idle_fps("0"), Some(0));
        assert_eq!(parse_window_idle_fps("61"), None);
    }

    #[test]
    fn window_fps_accepts_1_to_60() {
        assert_eq!(parse_window_fps("30"), Some(30));
        assert_eq!(parse_window_fps(" 60 "), Some(60));
        assert_eq!(parse_window_fps("1"), Some(1));
        assert_eq!(parse_window_fps("0"), None);
        assert_eq!(parse_window_fps("61"), None);
        assert_eq!(parse_window_fps("x"), None);
    }
}
