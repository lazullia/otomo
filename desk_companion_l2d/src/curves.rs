//! r7: motion3.json の曲線を自前で読んで値を出す最小のもの（公式 Core の側で待機の動きを当てるため。mocari を使わない）。
//! 読むのは Meta.Duration・Meta.Loop・Curves（Target・Id・Segments）。区間の種類は 0 直線・1 ベジェ・2 段・3 逆の段。
//! フェードや重みは読まない（上書きで当てる）。

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Parameter,
    PartOpacity,
    Other,
}

#[derive(Debug, Clone)]
enum Seg {
    Linear([f32; 2]),
    Bezier([f32; 2], [f32; 2], [f32; 2]),
    Stepped([f32; 2]),
    InvStepped([f32; 2]),
}

#[derive(Debug, Clone)]
pub struct Curve {
    pub target: Target,
    pub id: String,
    start: [f32; 2],
    segs: Vec<Seg>,
}

#[derive(Debug, Clone)]
pub struct CurveMotion {
    pub duration: f32,
    pub looping: bool,
    pub curves: Vec<Curve>,
    pub t: f32,
}

fn seg_end(s: &Seg) -> [f32; 2] {
    match s {
        Seg::Linear(p) | Seg::Stepped(p) | Seg::InvStepped(p) => *p,
        Seg::Bezier(_, _, p) => *p,
    }
}

fn bez(a: f32, b: f32, c: f32, d: f32, u: f32) -> f32 {
    let v = 1.0 - u;
    v * v * v * a + 3.0 * v * v * u * b + 3.0 * v * u * u * c + u * u * u * d
}

impl Curve {
    pub fn eval(&self, t: f32) -> f32 {
        let mut p0 = self.start;
        if t <= p0[0] {
            return p0[1];
        }
        for s in &self.segs {
            let p1 = seg_end(s);
            // 区間の終わりの時刻ちょうどは次の区間（段の区間で、終わりの時刻に終わりの値になる）
            if t < p1[0] {
                let span = (p1[0] - p0[0]).max(1e-6);
                return match s {
                    Seg::Linear(_) => p0[1] + (p1[1] - p0[1]) * ((t - p0[0]) / span),
                    Seg::Stepped(_) => p0[1],
                    Seg::InvStepped(_) => p1[1],
                    Seg::Bezier(c1, c2, _) => {
                        // 時刻 t になる u を二分で探す（AreBeziersRestricted が false でも使える）
                        let (mut lo, mut hi) = (0.0f32, 1.0f32);
                        for _ in 0..24 {
                            let mid = 0.5 * (lo + hi);
                            if bez(p0[0], c1[0], c2[0], p1[0], mid) < t {
                                lo = mid;
                            } else {
                                hi = mid;
                            }
                        }
                        bez(p0[1], c1[1], c2[1], p1[1], 0.5 * (lo + hi))
                    }
                };
            }
            p0 = p1;
        }
        p0[1]
    }
}

impl CurveMotion {
    pub fn parse(text: &str) -> Result<Self, String> {
        let j: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("motion3: {e}"))?;
        let meta = &j["Meta"];
        let duration = meta["Duration"].as_f64().unwrap_or(0.0) as f32;
        let looping = meta["Loop"].as_bool().unwrap_or(false);
        let mut curves = Vec::new();
        for c in j["Curves"].as_array().map(|v| v.as_slice()).unwrap_or(&[]) {
            let target = match c["Target"].as_str() {
                Some("Parameter") => Target::Parameter,
                Some("PartOpacity") => Target::PartOpacity,
                _ => Target::Other,
            };
            let id = c["Id"].as_str().unwrap_or("").to_string();
            let s: Vec<f32> = c["Segments"]
                .as_array()
                .map(|v| v.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect())
                .unwrap_or_default();
            if s.len() < 2 {
                continue;
            }
            let mut segs = Vec::new();
            let mut i = 2;
            while i < s.len() {
                let kind = s[i] as i32;
                let need = if kind == 1 { 6 } else { 2 };
                if i + need >= s.len() {
                    break;
                }
                let g = |k: usize| s.get(i + k).copied().unwrap_or(0.0);
                segs.push(match kind {
                    0 => Seg::Linear([g(1), g(2)]),
                    1 => Seg::Bezier([g(1), g(2)], [g(3), g(4)], [g(5), g(6)]),
                    2 => Seg::Stepped([g(1), g(2)]),
                    3 => Seg::InvStepped([g(1), g(2)]),
                    _ => return Err(format!("motion3: 区間の種類 {kind} を知らない（{id}）")),
                });
                i += need + 1;
            }
            curves.push(Curve {
                target,
                id,
                start: [s[0], s[1]],
                segs,
            });
        }
        Ok(Self {
            duration,
            looping,
            curves,
            t: 0.0,
        })
    }

    pub fn load(p: &Path) -> Result<Self, String> {
        Self::parse(&std::fs::read_to_string(p).map_err(|e| format!("motion3: {e}"))?)
    }

    /// dt 秒進める（ループなら巻き戻す）。
    pub fn tick(&mut self, dt: f32) {
        self.t += dt;
        if self.looping && self.duration > 0.0 {
            self.t %= self.duration;
        } else {
            self.t = self.t.min(self.duration);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_step_and_bezier() {
        let m = CurveMotion::parse(
            r#"{"Meta":{"Duration":3,"Loop":true},"Curves":[
            {"Target":"Parameter","Id":"A","Segments":[0,0, 0,1,1, 2,2,0, 3,3,5]},
            {"Target":"Parameter","Id":"B","Segments":[0,0, 1,0.33,0,0.66,1,1,1]}]}"#,
        )
        .unwrap();
        let a = &m.curves[0];
        assert!((a.eval(0.5) - 0.5).abs() < 1e-5);
        assert!((a.eval(1.5) - 1.0).abs() < 1e-5); // 段: 前の値のまま
        assert!((a.eval(1.0) - 1.0).abs() < 1e-5); // 区間の終わりの時刻ちょうどは次の区間の始まりの値
        assert!((a.eval(2.5) - 5.0).abs() < 1e-5); // 逆の段: 先の値
        let b = &m.curves[1];
        assert!((b.eval(0.5) - 0.5).abs() < 0.02);
        assert!(b.eval(0.0).abs() < 1e-6 && (b.eval(1.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn loop_wraps() {
        let mut m =
            CurveMotion::parse(r#"{"Meta":{"Duration":2,"Loop":true},"Curves":[]}"#).unwrap();
        m.tick(2.5);
        assert!((m.t - 0.5).abs() < 1e-5);
    }
}
