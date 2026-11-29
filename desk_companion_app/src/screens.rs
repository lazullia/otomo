//! r95: 画面の一覧（`--window-follow-extra`。オーナーの話 2026-11-09「iPad がつながってる時とかは、そっちに移動するとかできたら」）。
//!
//! - Mac の CoreGraphics から、いま使える画面の位置と大きさ（左上が原点の、メインの画面の座標。minifb の
//!   `set_position` と同じ）を読む。ミラーで映しているだけの画面は数えない
//! - 「メインでない画面」が現れたら窓をその真ん中へ移し、消えたら移す前の場所へ戻す。どちらも変わり目の 1 回だけで、
//!   その後に手で動かしたのは邪魔しない。iPad（Sidecar）を想定しているが、画面の名前は見ていない（2 枚目の画面なら何でも）

/// 画面 1 枚（ポイント。左上が原点）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub main: bool,
}

#[cfg(target_os = "macos")]
mod mac {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGGetActiveDisplayList(max: u32, ids: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayBounds(id: u32) -> CGRect;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayMirrorsDisplay(id: u32) -> u32;
    }
    pub fn list() -> Vec<super::Screen> {
        let mut ids = [0u32; 16];
        let mut n = 0u32;
        // SAFETY: 長さ 16 の並びと数の入れ物を渡す（CoreGraphics の決まりどおり）
        let ok = unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut n) } == 0;
        if !ok {
            return Vec::new();
        }
        // SAFETY: 引数なし
        let main = unsafe { CGMainDisplayID() };
        ids[..(n as usize).min(16)]
            .iter()
            // SAFETY: いま使える画面の番号を渡す
            .filter(|&&id| unsafe { CGDisplayMirrorsDisplay(id) } == 0)
            .map(|&id| {
                // SAFETY: 同上
                let r = unsafe { CGDisplayBounds(id) };
                super::Screen {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                    main: id == main,
                }
            })
            .collect()
    }
}

/// いま使える画面（Mac のほかでは空）
pub fn list() -> Vec<Screen> {
    #[cfg(target_os = "macos")]
    {
        mac::list()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// 移す先の画面（メインでない画面のうち、いちばん大きいもの）
pub fn extra(screens: &[Screen]) -> Option<Screen> {
    screens
        .iter()
        .filter(|s| !s.main)
        .copied()
        .max_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)))
}

/// 窓（幅 w・高さ h）をその画面の真ん中に置く左上。画面より大きければ左上をそろえる
pub fn center_on(s: &Screen, w: f64, h: f64) -> (isize, isize) {
    let x = s.x + ((s.w - w) / 2.0).max(0.0);
    let y = s.y + ((s.h - h) / 2.0).max(0.0);
    (x.round() as isize, y.round() as isize)
}

/// 変わり目を見る。2 枚目の画面が現れたら `Move(先)`、消えたら `Back`
#[derive(Debug, Default)]
pub struct Follow {
    on: Option<Screen>,
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Move(Screen),
    Back,
}

impl Follow {
    pub fn step(&mut self, screens: &[Screen]) -> Option<Step> {
        let now = extra(screens);
        let out = match (self.on, now) {
            (None, Some(s)) => Some(Step::Move(s)),
            (Some(a), Some(b)) if a != b => Some(Step::Move(b)),
            (Some(_), None) => Some(Step::Back),
            _ => None,
        };
        self.on = now;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-11-09 のオーナーの机: 縦置きのモニター（メイン）と、左に Sidecar の iPad
    const MON: Screen = Screen {
        x: 0.0,
        y: 0.0,
        w: 1080.0,
        h: 1920.0,
        main: true,
    };
    const PAD: Screen = Screen {
        x: -960.0,
        y: 0.0,
        w: 960.0,
        h: 768.0,
        main: false,
    };

    #[test]
    fn moves_when_ipad_appears_and_back_when_gone() {
        let mut f = Follow::default();
        assert_eq!(f.step(&[MON]), None, "1 枚だけなら何もしない");
        assert_eq!(f.step(&[MON, PAD]), Some(Step::Move(PAD)));
        assert_eq!(
            f.step(&[MON, PAD]),
            None,
            "続けては動かさない（手で動かしたのを邪魔しない）"
        );
        assert_eq!(f.step(&[MON]), Some(Step::Back));
        assert_eq!(f.step(&[MON]), None);
        // 置き場所が変わった（iPad を右に並べ替えた）ら移し直す
        let right = Screen { x: 1080.0, ..PAD };
        f.step(&[MON, PAD]);
        assert_eq!(f.step(&[MON, right]), Some(Step::Move(right)));
    }

    #[test]
    fn centers_and_clamps() {
        assert_eq!(center_on(&PAD, 560.0, 640.0), (-760, 64));
        // 画面より大きい窓は左上をそろえる
        assert_eq!(center_on(&PAD, 1200.0, 900.0), (-960, 0));
        assert!(list().iter().filter(|s| s.main).count() <= 1);
    }
}
