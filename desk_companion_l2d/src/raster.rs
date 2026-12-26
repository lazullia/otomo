//! 三角形を CPU で貼り込む最小の描き手。色は乗算済みのアルファ（premultiplied）で持つ。
//! 重ね方は r4 で mocari（MIT）の wgpu の描き方（live2d_blend_state）に合わせた式（r8 で mocari の依存は外し、式だけが残る）:
//! 通常 = src + dst×(1−src.a)、加算 = src + dst、乗算 = src×dst + dst×(1−src.a)。
//! マスクは画面と同じ大きさの 0〜1 の面に、マスクに使う図形のテクスチャのアルファを加算して作る。

/// RGBA8（乗算前）のテクスチャ。
#[derive(Debug, Clone)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    /// 乗算済み・0〜1 の RGBA。
    pub texels: Vec<[f32; 4]>,
}

impl Texture {
    /// RGBA8 から作る。`shrink`（1・2・4…）で縦横を割って平均し、小さくしてから持つ。
    pub fn from_rgba8(width: u32, height: u32, rgba: &[u8], shrink: u32) -> Self {
        let k = shrink.max(1);
        let (w, h) = ((width / k).max(1), (height / k).max(1));
        let mut texels = vec![[0.0f32; 4]; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0.0f32; 4];
                for dy in 0..k {
                    for dx in 0..k {
                        let sx = (x * k + dx).min(width - 1);
                        let sy = (y * k + dy).min(height - 1);
                        let i = ((sy * width + sx) * 4) as usize;
                        let a = rgba[i + 3] as f32 / 255.0;
                        acc[0] += rgba[i] as f32 / 255.0 * a;
                        acc[1] += rgba[i + 1] as f32 / 255.0 * a;
                        acc[2] += rgba[i + 2] as f32 / 255.0 * a;
                        acc[3] += a;
                    }
                }
                let n = (k * k) as f32;
                texels[(y * w + x) as usize] = [acc[0] / n, acc[1] / n, acc[2] / n, acc[3] / n];
            }
        }
        Self {
            width: w,
            height: h,
            texels,
        }
    }

    pub fn opaque_in(&self, u: (f32, f32), v: (f32, f32)) -> bool {
        let span = |lo: f32, hi: f32, n: u32| {
            let f = |t: f32| (t.clamp(0.0, 1.0) * n as f32 - 0.5).max(0.0);
            let a = (f(lo) as u32).saturating_sub(1);
            let b = (f(hi) as u32 + 2).min(n - 1);
            (a.min(n - 1), b)
        };
        if !(u.0.is_finite() && u.1.is_finite() && v.0.is_finite() && v.1.is_finite()) {
            return false;
        }
        let (x0, x1) = span(u.0, u.1, self.width);
        let (y0, y1) = span(v.0, v.1, self.height);
        (y0..=y1).all(|y| {
            let row = (y * self.width) as usize;
            self.texels[row + x0 as usize..=row + x1 as usize]
                .iter()
                .all(|t| t[3] == 1.0)
        })
    }

    #[inline(always)]
    fn corners(&self, u: f32, v: f32) -> ([usize; 4], f32, f32) {
        let fx = (u.clamp(0.0, 1.0) * self.width as f32 - 0.5).max(0.0);
        let fy = (v.clamp(0.0, 1.0) * self.height as f32 - 0.5).max(0.0);
        let (x0, y0) = (fx as u32, fy as u32);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let w = self.width;
        let at = |x: u32, y: u32| (y * w + x) as usize;
        ([at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1)], tx, ty)
    }

    #[inline(always)]
    fn lerp(&self, k: &[usize; 4], tx: f32, ty: f32, i: usize) -> f32 {
        let t = &self.texels;
        let (a, b, c, d) = (t[k[0]][i], t[k[1]][i], t[k[2]][i], t[k[3]][i]);
        let top = a + (b - a) * tx;
        let bot = c + (d - c) * tx;
        top + (bot - top) * ty
    }

    #[inline(always)]
    pub fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let (k, tx, ty) = self.corners(u, v);
        let mut o = [0.0; 4];
        for (i, x) in o.iter_mut().enumerate() {
            *x = self.lerp(&k, tx, ty, i);
        }
        o
    }

    #[inline(always)]
    pub fn sample_alpha(&self, u: f32, v: f32) -> f32 {
        let (k, tx, ty) = self.corners(u, v);
        self.lerp(&k, tx, ty, 3)
    }

    #[inline(always)]
    fn sample_if_visible(&self, u: f32, v: f32) -> Option<[f32; 4]> {
        let (k, tx, ty) = self.corners(u, v);
        let a = self.lerp(&k, tx, ty, 3);
        if a <= 0.0 {
            return None;
        }
        Some([
            self.lerp(&k, tx, ty, 0),
            self.lerp(&k, tx, ty, 1),
            self.lerp(&k, tx, ty, 2),
            a,
        ])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    Normal,
    Additive,
    Multiplicative,
}

/// 1 つの図形の描き方。
pub struct Paint<'a> {
    pub texture: &'a Texture,
    pub opacity: f32,
    pub multiply: [f32; 3],
    pub screen: [f32; 3],
    pub blend: Blend,
    /// マスク（画面と同じ大きさ）と、反転するか。
    pub mask: Option<(&'a [f32], bool)>,
    pub cover: Option<(&'a [u16], u16)>,
}

/// 描く先（乗算済みの RGBA、0〜1）。
#[derive(Debug, Clone, Copy)]
pub struct Plate<'a> {
    pub px: &'a [[f32; 4]],
    pub w: usize,
    pub h: usize,
    pub x: isize,
    pub y: isize,
}

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub px: Vec<[f32; 4]>,
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            px: vec![[0.0; 4]; width * height],
        }
    }

    pub fn clear(&mut self, rgb: [f32; 3]) {
        for p in &mut self.px {
            *p = [rgb[0], rgb[1], rgb[2], 1.0];
        }
    }

    /// r150: 背景の画素列をそのまま写す（幅×高さに合うときだけ）。
    pub fn fill_from(&mut self, src: &[[f32; 4]]) {
        if src.len() == self.px.len() {
            self.px.copy_from_slice(src);
        }
    }

    pub fn fill_plate(&mut self, p: Plate, bg: [f32; 3]) {
        let fill = [bg[0], bg[1], bg[2], 1.0];
        let (w, h) = (self.width as isize, self.height as isize);
        if p.px.len() < p.w * p.h || self.px.len() < self.width * self.height {
            self.clear(bg);
            return;
        }
        let x0 = p.x.clamp(0, w);
        let x1 = (p.x + p.w as isize).clamp(0, w);
        for r in 0..h {
            let row = &mut self.px[(r * w) as usize..((r + 1) * w) as usize];
            let sr = r - p.y;
            if sr < 0 || sr >= p.h as isize || x0 >= x1 {
                row.fill(fill);
                continue;
            }
            row[..x0 as usize].fill(fill);
            row[x1 as usize..].fill(fill);
            let s0 = sr as usize * p.w + (x0 - p.x) as usize;
            row[x0 as usize..x1 as usize].copy_from_slice(&p.px[s0..s0 + (x1 - x0) as usize]);
        }
    }

    /// 背景のアルファを 0 にして、直後に描く前景（ルナ）のカバレッジだけを `px[i][3]` に集める。
    pub fn clear_alpha(&mut self) {
        for p in &mut self.px {
            p[3] = 0.0;
        }
    }

    /// 窓に渡す 0RGB の並び。
    pub fn to_0rgb(&self, out: &mut Vec<u32>) {
        out.clear();
        out.extend(self.px.iter().map(|p| {
            let c = |x: f32| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            (c(p[0]) << 16) | (c(p[1]) << 8) | c(p[2])
        }));
    }

    /// 前景のアルファ（`p[3]`）に応じて部屋の環境光ティントを掛けながら 0RGB へ変換する。
    /// `tint == [1.0; 3]` のときは通常の `to_0rgb` と同一。
    pub fn to_0rgb_tinted(&self, out: &mut Vec<u32>, tint: [f32; 3]) {
        if (tint[0] - 1.0).abs() < 1e-4
            && (tint[1] - 1.0).abs() < 1e-4
            && (tint[2] - 1.0).abs() < 1e-4
        {
            self.to_0rgb(out);
            return;
        }
        let dr = tint[0] - 1.0;
        let dg = tint[1] - 1.0;
        let db = tint[2] - 1.0;
        out.clear();
        out.extend(self.px.iter().map(|p| {
            let a = p[3].clamp(0.0, 1.0);
            let c = |x: f32| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            if a <= 0.001 {
                (c(p[0]) << 16) | (c(p[1]) << 8) | c(p[2])
            } else {
                let r = p[0] * (1.0 + dr * a);
                let g = p[1] * (1.0 + dg * a);
                let b = p[2] * (1.0 + db * a);
                (c(r) << 16) | (c(g) << 8) | c(b)
            }
        }));
    }

    /// RGBA8（PNG 用）。
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px {
            let a = p[3].clamp(0.0, 1.0);
            let un = |x: f32| {
                if a > 0.0 {
                    (x / a).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            };
            v.extend([
                (un(p[0]) * 255.0) as u8,
                (un(p[1]) * 255.0) as u8,
                (un(p[2]) * 255.0) as u8,
                (a * 255.0) as u8,
            ]);
        }
        v
    }
}

/// 画面の座標（px）と uv を持つ頂点。
#[derive(Debug, Clone, Copy)]
pub struct Vtx {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
}

fn edge(a: (f32, f32), b: (f32, f32), p: (f32, f32)) -> f32 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}

fn top_left(p: &Vtx, q: &Vtx) -> bool {
    let (dx, dy) = (q.x - p.x, q.y - p.y);
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}

fn inside(w: f32, top_left: bool) -> bool {
    w > 0.0 || (w == 0.0 && top_left)
}

struct Tri<'v> {
    a: &'v Vtx,
    b: &'v Vtx,
    d: &'v Vtx,
    inv_area: f32,
    tl: [bool; 3],
    minx: i64,
    maxx: i64,
    miny: i64,
    maxy: i64,
    bounds: [Option<EdgeBound>; 3],
}

#[derive(Clone, Copy)]
struct EdgeBound {
    px: f64,
    py: f64,
    dx: f64,
    dy: f64,
    slack: f64,
}

impl<'v> Tri<'v> {
    fn new(
        a: &'v Vtx,
        b0: &'v Vtx,
        d0: &'v Vtx,
        width: usize,
        y0: usize,
        y1: usize,
    ) -> Option<Self> {
        let miny = a.y.min(b0.y).min(d0.y).floor().max(y0 as f32) as i64;
        let maxy = a.y.max(b0.y).max(d0.y).ceil().min(y1 as f32 - 1.0) as i64;
        if miny > maxy {
            return None;
        }
        let area0 = edge((a.x, a.y), (b0.x, b0.y), (d0.x, d0.y));
        if area0.abs() < 1e-8 {
            return None;
        }
        let (b, d) = if area0 > 0.0 { (b0, d0) } else { (d0, b0) };
        let minx = a.x.min(b.x).min(d.x).floor().max(0.0) as i64;
        let maxx = a.x.max(b.x).max(d.x).ceil().min(width as f32 - 1.0) as i64;
        let reach = (maxx - minx).max(maxy - miny) as f64 + 2.0;
        let cmax = [a, b, d]
            .iter()
            .map(|p| p.x.abs().max(p.y.abs()) as f64)
            .fold(0.0, f64::max)
            + reach;
        let bound = |p: &Vtx, q: &Vtx| {
            let (dx, dy) = ((q.x - p.x) as f64, (q.y - p.y) as f64);
            let err = 16.0 * f32::EPSILON as f64 * (dx.abs() + dy.abs()) * (reach + cmax);
            let slack = 1.0 + err / dy.abs();
            (dy != 0.0 && slack < reach).then_some(EdgeBound {
                px: p.x as f64,
                py: p.y as f64,
                dx,
                dy,
                slack,
            })
        };
        Some(Self {
            a,
            b,
            d,
            inv_area: 1.0 / area0.abs(),
            tl: [top_left(b, d), top_left(d, a), top_left(a, b)],
            minx,
            maxx,
            miny,
            maxy,
            bounds: [bound(b, d), bound(d, a), bound(a, b)],
        })
    }

    fn span(&self, y: i64) -> (i64, i64) {
        let py = y as f64 + 0.5;
        let (mut lo, mut hi) = (self.minx as f64, self.maxx as f64);
        for e in self.bounds.iter().flatten() {
            let cross = e.px + e.dx * (py - e.py) / e.dy - 0.5;
            if e.dy < 0.0 {
                lo = lo.max((cross - e.slack).floor());
            } else {
                hi = hi.min((cross + e.slack).ceil());
            }
        }
        (lo as i64, hi as i64)
    }

    fn row(&self, y: i64) -> Row {
        let (a, b, d) = (self.a, self.b, self.d);
        let py = y as f32 + 0.5;
        let e = |p: &Vtx, q: &Vtx| (p.x, q.y - p.y, (q.x - p.x) * (py - p.y));
        Row {
            e: [e(b, d), e(d, a), e(a, b)],
            inv_area: self.inv_area,
            tl: self.tl,
        }
    }

    #[cfg(test)]
    fn weights(&self, x: i64, y: i64) -> Option<[f32; 3]> {
        let (a, b, d) = (self.a, self.b, self.d);
        let p = (x as f32 + 0.5, y as f32 + 0.5);
        let w0 = edge((b.x, b.y), (d.x, d.y), p) * self.inv_area;
        let w1 = edge((d.x, d.y), (a.x, a.y), p) * self.inv_area;
        let w2 = edge((a.x, a.y), (b.x, b.y), p) * self.inv_area;
        (inside(w0, self.tl[0]) && inside(w1, self.tl[1]) && inside(w2, self.tl[2]))
            .then_some([w0, w1, w2])
    }
}

struct Row {
    e: [(f32, f32, f32); 3],
    inv_area: f32,
    tl: [bool; 3],
}

impl Row {
    #[inline(always)]
    fn weights(&self, x: i64) -> Option<[f32; 3]> {
        let px = x as f32 + 0.5;
        let w = |(ox, dy, k): (f32, f32, f32)| (k - dy * (px - ox)) * self.inv_area;
        let (w0, w1, w2) = (w(self.e[0]), w(self.e[1]), w(self.e[2]));
        (inside(w0, self.tl[0]) && inside(w1, self.tl[1]) && inside(w2, self.tl[2]))
            .then_some([w0, w1, w2])
    }
}

/// 描く先の横長の帯（行 y0..y1）。帯ごとに別のスレッドで描ける（画素は互いに独立なので）。
pub struct Band<'a> {
    pub px: &'a mut [[f32; 4]],
    pub width: usize,
    pub y0: usize,
    pub y1: usize,
}

/// 三角形の並び（index 3 つずつ）を描く。戻り値は塗った画素の数。
pub fn draw_triangles(c: &mut Canvas, v: &[Vtx], idx: &[u16], paint: &Paint) -> usize {
    let (width, height) = (c.width, c.height);
    let mut band = Band {
        px: &mut c.px,
        width,
        y0: 0,
        y1: height,
    };
    draw_triangles_band(&mut band, v, idx, paint)
}

pub fn draw_triangles_band(c: &mut Band, v: &[Vtx], idx: &[u16], paint: &Paint) -> usize {
    let plain = paint.multiply == [1.0; 3] && paint.screen == [0.0; 3];
    macro_rules! go {
        ($m:literal) => {
            match (paint.blend, plain) {
                (Blend::Normal, true) => fill::<$m, 0, true>(c, v, idx, paint),
                (Blend::Normal, false) => fill::<$m, 0, false>(c, v, idx, paint),
                (Blend::Additive, true) => fill::<$m, 1, true>(c, v, idx, paint),
                (Blend::Additive, false) => fill::<$m, 1, false>(c, v, idx, paint),
                (Blend::Multiplicative, true) => fill::<$m, 2, true>(c, v, idx, paint),
                (Blend::Multiplicative, false) => fill::<$m, 2, false>(c, v, idx, paint),
            }
        };
    }
    match paint.mask {
        None => go!(0),
        Some((_, false)) => go!(1),
        Some((_, true)) => go!(2),
    }
}

fn tris<'v>(
    v: &'v [Vtx],
    idx: &'v [u16],
    width: usize,
    y0: usize,
    y1: usize,
) -> impl Iterator<Item = Tri<'v>> + 'v {
    idx.chunks_exact(3).filter_map(move |t| {
        let a = v.get(t[0] as usize)?;
        let b = v.get(t[1] as usize)?;
        let d = v.get(t[2] as usize)?;
        Tri::new(a, b, d, width, y0, y1)
    })
}

fn fill<const MASK: u8, const BLEND: u8, const PLAIN: bool>(
    c: &mut Band,
    v: &[Vtx],
    idx: &[u16],
    paint: &Paint,
) -> usize {
    let mut filled = 0;
    let tex = paint.texture;
    let mask = paint.mask.map_or(&[][..], |(m, _)| m);
    let (cover, me) = paint.cover.unwrap_or((&[][..], u16::MAX));
    let (width, y0) = (c.width, c.y0);
    for t in tris(v, idx, width, c.y0, c.y1) {
        let (a, b, d) = (t.a, t.b, t.d);
        for y in t.miny..=t.maxy {
            let (lo, hi) = t.span(y);
            if lo > hi {
                continue;
            }
            let row = t.row(y);
            let base = (y as usize - y0) * width;
            let px = &mut c.px[base..base + width];
            let mrow = if MASK == 0 {
                &[][..]
            } else {
                &mask[base..base + width]
            };
            let crow = if cover.is_empty() {
                &[][..]
            } else {
                &cover[base..base + width]
            };
            for x in lo..=hi {
                let xi = x as usize;
                if !crow.is_empty() && crow[xi] > me {
                    continue;
                }
                let Some([w0, w1, w2]) = row.weights(x) else {
                    continue;
                };
                let m = match MASK {
                    0 => 1.0,
                    1 => mrow[xi],
                    _ => 1.0 - mrow[xi],
                };
                if MASK != 0 && m <= 0.0 {
                    continue;
                }
                let u = w0 * a.u + w1 * b.u + w2 * d.u;
                let vv = w0 * a.v + w1 * b.v + w2 * d.v;
                let Some(s) = tex.sample_if_visible(u, vv) else {
                    continue;
                };
                let src = if PLAIN {
                    let k = if MASK == 0 {
                        paint.opacity
                    } else {
                        paint.opacity * m
                    };
                    [s[0] * k, s[1] * k, s[2] * k, s[3] * k]
                } else {
                    let a0 = s[3];
                    let mut rgb = [s[0] / a0, s[1] / a0, s[2] / a0];
                    for (k, x) in rgb.iter_mut().enumerate() {
                        *x *= paint.multiply[k];
                        *x = *x + paint.screen[k] - *x * paint.screen[k];
                    }
                    let alpha = if MASK == 0 {
                        a0 * paint.opacity
                    } else {
                        a0 * paint.opacity * m
                    };
                    [rgb[0] * alpha, rgb[1] * alpha, rgb[2] * alpha, alpha]
                };
                let dst = &mut px[xi];
                match BLEND {
                    0 => {
                        for k in 0..4 {
                            dst[k] = src[k] + dst[k] * (1.0 - src[3]);
                        }
                    }
                    1 => {
                        for k in 0..3 {
                            dst[k] += src[k];
                        }
                    }
                    _ => {
                        for k in 0..3 {
                            dst[k] = src[k] * dst[k] + dst[k] * (1.0 - src[3]);
                        }
                    }
                }
                filled += 1;
            }
        }
    }
    filled
}

#[allow(clippy::too_many_arguments)]
pub fn cover_band(
    cover: &mut [u16],
    width: usize,
    y0: usize,
    y1: usize,
    v: &[Vtx],
    idx: &[u16],
    opaque: &[bool],
    mark: u16,
) {
    for (t, _) in idx.chunks_exact(3).zip(opaque).filter(|(_, o)| **o) {
        let (Some(a), Some(b), Some(d)) = (
            v.get(t[0] as usize),
            v.get(t[1] as usize),
            v.get(t[2] as usize),
        ) else {
            continue;
        };
        let Some(t) = Tri::new(a, b, d, width, y0, y1) else {
            continue;
        };
        for y in t.miny..=t.maxy {
            let (lo, hi) = t.span(y);
            if lo > hi {
                continue;
            }
            let row = t.row(y);
            let base = (y as usize - y0) * width;
            let crow = &mut cover[base..base + width];
            for x in lo..=hi {
                if row.weights(x).is_some() {
                    crow[x as usize] = mark;
                }
            }
        }
    }
}

/// マスクの面に、図形のテクスチャのアルファを加算する（1 で頭打ち）。
pub fn draw_mask(
    mask: &mut [f32],
    width: usize,
    height: usize,
    v: &[Vtx],
    idx: &[u16],
    tex: &Texture,
) {
    draw_mask_band(mask, width, 0, height, v, idx, tex)
}

/// 帯（行 y0..y1）の中だけのマスクを作る。
pub fn draw_mask_band(
    mask: &mut [f32],
    width: usize,
    y0: usize,
    y1: usize,
    v: &[Vtx],
    idx: &[u16],
    tex: &Texture,
) {
    let all = (0, width as i64, y0 as i64, y1 as i64);
    draw_mask_clip(mask, width, y0, y1, all, v, idx, tex)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_mask_clip(
    mask: &mut [f32],
    width: usize,
    y0: usize,
    y1: usize,
    clip: (i64, i64, i64, i64),
    v: &[Vtx],
    idx: &[u16],
    tex: &Texture,
) {
    let (cx0, cx1, cy0, cy1) = clip;
    for t in tris(v, idx, width, y0, y1) {
        let (a, b, d) = (t.a, t.b, t.d);
        for y in t.miny.max(cy0)..=t.maxy.min(cy1 - 1) {
            let (lo, hi) = t.span(y);
            let (lo, hi) = (lo.max(cx0), hi.min(cx1 - 1));
            if lo > hi {
                continue;
            }
            let row = t.row(y);
            let base = (y as usize - y0) * width;
            let mrow = &mut mask[base..base + width];
            for x in lo..=hi {
                let Some([w0, w1, w2]) = row.weights(x) else {
                    continue;
                };
                let s = tex.sample_alpha(
                    w0 * a.u + w1 * b.u + w2 * d.u,
                    w0 * a.v + w1 * b.v + w2 * d.v,
                );
                let m = &mut mrow[x as usize];
                *m = (*m + s).min(1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white() -> Texture {
        Texture::from_rgba8(2, 2, &[255u8; 16], 1)
    }

    fn quad(x0: f32, y0: f32, x1: f32, y1: f32) -> (Vec<Vtx>, Vec<u16>) {
        (
            vec![
                Vtx {
                    x: x0,
                    y: y0,
                    u: 0.0,
                    v: 0.0,
                },
                Vtx {
                    x: x1,
                    y: y0,
                    u: 1.0,
                    v: 0.0,
                },
                Vtx {
                    x: x1,
                    y: y1,
                    u: 1.0,
                    v: 1.0,
                },
                Vtx {
                    x: x0,
                    y: y1,
                    u: 0.0,
                    v: 1.0,
                },
            ],
            vec![0, 1, 2, 0, 2, 3],
        )
    }

    fn paint(t: &Texture) -> Paint<'_> {
        Paint {
            texture: t,
            opacity: 1.0,
            multiply: [1.0; 3],
            screen: [0.0; 3],
            blend: Blend::Normal,
            mask: None,
            cover: None,
        }
    }

    #[test]
    fn fills_quad_exactly_once() {
        let t = white();
        let mut c = Canvas::new(10, 10);
        let (v, i) = quad(2.0, 2.0, 6.0, 6.0);
        let n = draw_triangles(&mut c, &v, &i, &paint(&t));
        assert_eq!(n, 16);
        assert_eq!(c.px[3 * 10 + 3], [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(c.px[0], [0.0; 4]);
    }

    #[test]
    fn opacity_multiply_and_blends() {
        let t = white();
        let (v, i) = quad(0.0, 0.0, 4.0, 4.0);
        let mut c = Canvas::new(4, 4);
        c.clear([0.0, 0.0, 1.0]);
        let mut p = paint(&t);
        p.opacity = 0.5;
        p.multiply = [1.0, 0.0, 0.0];
        draw_triangles(&mut c, &v, &i, &p);
        let px = c.px[5];
        assert!((px[0] - 0.5).abs() < 1e-5 && px[1].abs() < 1e-5 && (px[2] - 0.5).abs() < 1e-5);
        let mut c2 = Canvas::new(4, 4);
        c2.clear([0.25, 0.25, 0.25]);
        let mut p2 = paint(&t);
        p2.blend = Blend::Additive;
        draw_triangles(&mut c2, &v, &i, &p2);
        assert!((c2.px[5][0] - 1.25).abs() < 1e-5);
        let mut c3 = Canvas::new(4, 4);
        c3.clear([0.5, 0.5, 0.5]);
        let mut p3 = paint(&t);
        p3.blend = Blend::Multiplicative;
        draw_triangles(&mut c3, &v, &i, &p3);
        assert!((c3.px[5][0] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn mask_and_inverted_mask() {
        let t = white();
        let (mv, mi) = quad(0.0, 0.0, 2.0, 4.0);
        let mut mask = vec![0.0f32; 16];
        draw_mask(&mut mask, 4, 4, &mv, &mi, &t);
        assert_eq!(mask.iter().filter(|m| **m >= 1.0).count(), 8);
        let (v, i) = quad(0.0, 0.0, 4.0, 4.0);
        let mut c = Canvas::new(4, 4);
        let mut p = paint(&t);
        p.mask = Some((&mask, false));
        assert_eq!(draw_triangles(&mut c, &v, &i, &p), 8);
        let mut c2 = Canvas::new(4, 4);
        p.mask = Some((&mask, true));
        assert_eq!(draw_triangles(&mut c2, &v, &i, &p), 8);
        assert_eq!(c2.px[0][3], 0.0);
        assert_eq!(c2.px[3][3], 1.0);
    }

    #[test]
    fn bands_match_whole() {
        let t = Texture::from_rgba8(
            2,
            2,
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
            ],
            1,
        );
        let v = vec![
            Vtx {
                x: 0.3,
                y: 0.7,
                u: 0.0,
                v: 0.0,
            },
            Vtx {
                x: 15.2,
                y: 3.1,
                u: 1.0,
                v: 0.2,
            },
            Vtx {
                x: 6.6,
                y: 15.9,
                u: 0.4,
                v: 1.0,
            },
        ];
        let i = [0u16, 1, 2];
        let mut whole = Canvas::new(16, 16);
        let n = draw_triangles(&mut whole, &v, &i, &paint(&t));
        let mut split = Canvas::new(16, 16);
        let mut total = 0;
        for (k, chunk) in split.px.chunks_mut(16 * 5).enumerate() {
            let y0 = k * 5;
            let y1 = (y0 + 5).min(16);
            let mut b = Band {
                px: chunk,
                width: 16,
                y0,
                y1,
            };
            total += draw_triangles_band(&mut b, &v, &i, &paint(&t));
        }
        assert_eq!(n, total);
        assert_eq!(whole.px, split.px);
    }

    #[test]
    fn span_keeps_every_pixel_the_box_would_fill() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = |scale: f32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 1_000_003) as f32 / 1_000_003.0 * scale
        };
        let mut checked = 0;
        for k in 0..900 {
            let (spread, off) = match k % 3 {
                0 => (40.0, -10.0),
                1 => (600.0, -100.0),
                _ => (4000.0, -1500.0),
            };
            let mut p = || Vtx {
                x: rnd(spread) + off,
                y: rnd(spread) + off,
                u: 0.0,
                v: 0.0,
            };
            let (a, b, d) = (p(), p(), p());
            let Some(t) = Tri::new(&a, &b, &d, 400, 0, 500) else {
                continue;
            };
            for y in t.miny..=t.maxy {
                let (lo, hi) = t.span(y);
                for x in t.minx..=t.maxx {
                    if t.weights(x, y).is_some() {
                        assert!(lo <= x && x <= hi, "tri {k} row {y} x {x} span {lo}..{hi}");
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 30_000);
    }

    #[test]
    fn shrink_averages() {
        let rgba = [255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255, 0, 0, 0, 0];
        let t = Texture::from_rgba8(2, 2, &rgba, 2);
        assert_eq!((t.width, t.height), (1, 1));
        assert!((t.texels[0][3] - 0.5).abs() < 1e-6 && (t.texels[0][0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn fill_plate_shows_the_window_of_a_larger_plate() {
        let src: Vec<[f32; 4]> = (0..16).map(|i| [i as f32, 0.0, 0.0, 1.0]).collect();
        let mut c = Canvas::new(2, 2);
        c.fill_plate(
            Plate {
                px: &src,
                w: 4,
                h: 4,
                x: -1,
                y: -2,
            },
            [0.5, 0.5, 0.5],
        );
        let reds: Vec<f32> = c.px.iter().map(|p| p[0]).collect();
        assert_eq!(reds, vec![9.0, 10.0, 13.0, 14.0]);
    }

    #[test]
    fn fill_plate_pads_uncovered_edges_with_bg() {
        let src = vec![[1.0, 1.0, 1.0, 1.0]; 4];
        let mut c = Canvas::new(3, 3);
        c.fill_plate(
            Plate {
                px: &src,
                w: 2,
                h: 2,
                x: 1,
                y: 1,
            },
            [0.0, 0.0, 0.0],
        );
        let reds: Vec<f32> = c.px.iter().map(|p| p[0]).collect();
        assert_eq!(reds, vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0]);
        c.fill_plate(
            Plate {
                px: &src,
                w: 2,
                h: 2,
                x: 5,
                y: 0,
            },
            [0.25, 0.0, 0.0],
        );
        assert!(c.px.iter().all(|p| p[0] == 0.25));
    }

    #[test]
    fn fill_from_copies_only_matching_length() {
        let mut c = Canvas::new(2, 2);
        c.clear([0.1, 0.2, 0.3]);
        // 長さが合わなければ何もしない
        c.fill_from(&[[1.0, 0.0, 0.0, 1.0]; 3]);
        assert_eq!(c.px[0], [0.1, 0.2, 0.3, 1.0]);
        // 一致すればそのまま写す
        let src = [
            [0.2, 0.3, 0.4, 1.0],
            [0.5, 0.6, 0.7, 1.0],
            [0.8, 0.9, 1.0, 1.0],
            [0.0, 0.1, 0.2, 1.0],
        ];
        c.fill_from(&src);
        assert_eq!(c.px, src);
    }

    #[test]
    fn to_0rgb_tinted_affects_foreground_only() {
        let mut c = Canvas::new(3, 1);
        c.px[0] = [1.0, 1.0, 1.0, 0.0]; // pure backdrop
        c.px[1] = [1.0, 1.0, 1.0, 1.0]; // opaque foreground
        c.px[2] = [1.0, 1.0, 1.0, 0.5]; // edge pixel
        let mut out = Vec::new();
        c.to_0rgb_tinted(&mut out, [0.5, 0.8, 1.0]);
        assert_eq!(out[0], 0x00ff_ffff);
        assert_eq!((out[1] >> 16) & 0xff, 128);
        assert_eq!((out[1] >> 8) & 0xff, 204);
        assert_eq!(out[1] & 0xff, 255);
        assert_eq!((out[2] >> 16) & 0xff, 191);
    }
}
