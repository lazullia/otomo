use crate::raster::{cover_band, draw_mask_clip, draw_triangles_band, Band, Blend, Paint, Texture, Vtx};

pub(crate) const MIN_BAND_ROWS: usize = 48;

pub(crate) struct MeshView<'a> {
    pub visible: bool,
    pub opacity: f32,
    pub texture: i32,
    pub indices: &'a [u16],
    pub masks: &'a [i32],
    pub opaque: &'a [bool],
    pub inverted: bool,
    pub blend: Blend,
    pub multiply: [f32; 3],
    pub screen: [f32; 3],
}

#[derive(Default)]
pub(crate) struct Scratch {
    pub threads: usize,
    pub order: Vec<usize>,
    pub screen: Vec<Vec<Vtx>>,
    pub rows: Vec<(i64, i64)>,
    pub cols: Vec<(i64, i64)>,
    pub masks: Vec<MaskBuf>,
    pub covers: Vec<Vec<u16>>,
}

#[derive(Default)]
pub(crate) struct MaskBuf {
    buf: Vec<f32>,
    shape: (usize, usize, usize),
    dirty: Rect,
}

type Rect = (i64, i64, i64, i64);

impl MaskBuf {
    fn prepare(&mut self, width: usize, y0: usize, y1: usize) {
        let shape = (width, y0, y1);
        if self.shape != shape {
            self.buf.clear();
            self.buf.resize(width * (y1 - y0), 0.0);
            self.shape = shape;
            self.dirty = (0, 0, 0, 0);
        }
    }

    fn reset(&mut self, next: Rect) {
        let (w, y0) = (self.shape.0, self.shape.1 as i64);
        let (x0, x1, ya, yb) = self.dirty;
        if x0 < x1 {
            for y in ya..yb {
                let base = (y - y0) as usize * w;
                self.buf[base + x0 as usize..base + x1 as usize].fill(0.0);
            }
        }
        self.dirty = next;
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct BandStats {
    pub masks_built: usize,
    pub pixels: usize,
}

pub(crate) fn band_count(height: usize, threads: usize) -> usize {
    threads.min(height / MIN_BAND_ROWS).max(1)
}

pub(crate) fn mesh_rows(v: &[Vtx]) -> (i64, i64) {
    extent(v.iter().map(|p| p.y))
}

pub(crate) fn mesh_cols(v: &[Vtx]) -> (i64, i64) {
    extent(v.iter().map(|p| p.x))
}

fn extent(it: impl Iterator<Item = f32>) -> (i64, i64) {
    let (lo, hi) = it.fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
        (lo.min(p), hi.max(p))
    });
    if lo > hi {
        return (1, 0);
    }
    (lo.floor() as i64, hi.ceil() as i64)
}

impl Scratch {
    pub fn paint(
        &mut self,
        px: &mut [[f32; 4]],
        width: usize,
        height: usize,
        views: &[MeshView],
        textures: &[Texture],
    ) -> Vec<BandStats> {
        let bands = band_count(height, self.threads.max(1));
        let band_h = height.div_ceil(bands).max(1);
        self.masks.resize_with(bands, MaskBuf::default);
        self.covers.resize_with(bands, Vec::new);
        let shared = Shared {
            order: &self.order,
            views,
            screen: &self.screen,
            rows: &self.rows,
            cols: &self.cols,
            textures,
            width,
        };
        let mut jobs = px
            .chunks_mut(width * band_h)
            .zip(self.masks.iter_mut().zip(self.covers.iter_mut()))
            .enumerate()
            .map(|(k, (chunk, (mask, cover)))| {
                let y0 = k * band_h;
                let y1 = (y0 + band_h).min(height);
                mask.prepare(width, y0, y1);
                cover.clear();
                cover.resize(width * (y1 - y0), 0);
                (
                    Band {
                        px: chunk,
                        width,
                        y0,
                        y1,
                    },
                    (mask, cover),
                )
            });
        let Some(first) = jobs.next() else {
            return Vec::new();
        };
        std::thread::scope(|sc| {
            let hs: Vec<_> = jobs
                .map(|(band, (mask, cover))| sc.spawn(move || shared.band(band, mask, cover)))
                .collect();
            let mut out = vec![shared.band(first.0, first.1 .0, first.1 .1)];
            out.extend(hs.into_iter().map(|h| h.join().expect("band")));
            out
        })
    }
}

#[derive(Clone, Copy)]
struct Shared<'s, 'v> {
    order: &'s [usize],
    views: &'s [MeshView<'v>],
    screen: &'s [Vec<Vtx>],
    rows: &'s [(i64, i64)],
    cols: &'s [(i64, i64)],
    textures: &'s [Texture],
    width: usize,
}

impl Shared<'_, '_> {
    fn drawn_in(&self, i: usize, y0: i64, y1: i64) -> bool {
        let m = &self.views[i];
        let (lo, hi) = self.rows[i];
        m.visible && m.opacity > 0.001 && hi >= y0 && lo < y1 && self.texture(m).is_some()
    }

    fn mask_rect(&self, from: usize, y0: i64, y1: i64) -> Rect {
        let key = self.views[self.order[from]].masks;
        let (mut x0, mut x1, mut ya, mut yb) = (self.width as i64, 0, y1, y0);
        for &i in &self.order[from..] {
            if !self.drawn_in(i, y0, y1) {
                continue;
            }
            let masks = self.views[i].masks;
            if masks.is_empty() {
                continue;
            }
            if masks != key {
                break;
            }
            let ((r0, r1), (c0, c1)) = (self.rows[i], self.cols.get(i).copied().unwrap_or((0, self.width as i64)));
            x0 = x0.min(c0.max(0));
            x1 = x1.max((c1 + 1).min(self.width as i64));
            ya = ya.min(r0.max(y0));
            yb = yb.max((r1 + 1).min(y1));
        }
        if x0 >= x1 || ya >= yb {
            return (0, 0, 0, 0);
        }
        (x0, x1, ya, yb)
    }

    fn texture(&self, m: &MeshView) -> Option<&Texture> {
        usize::try_from(m.texture)
            .ok()
            .and_then(|t| self.textures.get(t))
    }

    fn band(&self, mut band: Band, mask: &mut MaskBuf, cover: &mut [u16]) -> BandStats {
        let mut st = BandStats::default();
        let (y0, y1) = (band.y0 as i64, band.y1 as i64);
        let covering = self.order.len() < u16::MAX as usize;
        if covering {
            for (pos, &i) in self.order.iter().enumerate() {
                let m = &self.views[i];
                let (lo, hi) = self.rows[i];
                if !m.visible
                    || m.opacity != 1.0
                    || m.blend != Blend::Normal
                    || !m.masks.is_empty()
                    || hi < y0
                    || lo >= y1
                    || self.texture(m).is_none()
                    || !m.opaque.contains(&true)
                {
                    continue;
                }
                cover_band(
                    cover,
                    self.width,
                    band.y0,
                    band.y1,
                    &self.screen[i],
                    m.indices,
                    m.opaque,
                    pos as u16 + 1,
                );
            }
        }
        let mut mask_key: Option<&[i32]> = None;
        for (pos, &i) in self.order.iter().enumerate() {
            let m = &self.views[i];
            if !m.visible || m.opacity <= 0.001 {
                continue;
            }
            let (lo, hi) = self.rows[i];
            if hi < y0 || lo >= y1 {
                continue;
            }
            let Some(tex) = usize::try_from(m.texture)
                .ok()
                .and_then(|t| self.textures.get(t))
            else {
                continue;
            };
            let masks = m.masks;
            if !masks.is_empty() && mask_key != Some(masks) {
                let rect = self.mask_rect(pos, y0, y1);
                mask.reset(rect);
                let mask_buf = &mut mask.buf[..];
                for &mi in masks {
                    let Some(k) = usize::try_from(mi).ok().filter(|k| *k < self.views.len()) else {
                        continue;
                    };
                    let mm = &self.views[k];
                    if let Some(mt) = usize::try_from(mm.texture)
                        .ok()
                        .and_then(|t| self.textures.get(t))
                    {
                        draw_mask_clip(
                            mask_buf,
                            self.width,
                            band.y0,
                            band.y1,
                            rect,
                            &self.screen[k],
                            mm.indices,
                            mt,
                        );
                    }
                }
                mask_key = Some(masks);
                st.masks_built += 1;
            }
            let paint = Paint {
                texture: tex,
                opacity: m.opacity,
                multiply: m.multiply,
                screen: m.screen,
                blend: m.blend,
                mask: if masks.is_empty() {
                    None
                } else {
                    Some((&mask.buf[..], m.inverted))
                },
                cover: covering.then_some((&cover[..], pos as u16 + 1)),
            };
            st.pixels += draw_triangles_band(&mut band, &self.screen[i], m.indices, &paint);
        }
        st
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tex() -> Texture {
        Texture {
            width: 2,
            height: 2,
            texels: vec![
                [1.0, 0.0, 0.0, 1.0],
                [0.0, 1.0, 0.0, 1.0],
                [0.0, 0.0, 1.0, 1.0],
                [0.5, 0.5, 0.5, 0.5],
            ],
        }
    }

    fn quad(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vtx> {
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
        ]
    }

    const QUAD: [u16; 6] = [0, 1, 2, 0, 2, 3];

    fn scene(threads: usize, w: usize, h: usize) -> (Vec<[f32; 4]>, Vec<BandStats>) {
        let textures = vec![tex()];
        let view = |masks: &'static [i32], blend: Blend, opacity: f32| MeshView {
            visible: true,
            opacity,
            texture: 0,
            indices: &QUAD,
            masks,
            opaque: &[],
            inverted: false,
            blend,
            multiply: [1.0; 3],
            screen: [0.0; 3],
        };
        let views = vec![
            view(&[], Blend::Normal, 1.0),
            view(&[0], Blend::Normal, 0.8),
            view(&[], Blend::Additive, 0.5),
            view(&[0], Blend::Multiplicative, 0.7),
            view(&[], Blend::Normal, 0.9),
        ];
        let mut s = Scratch {
            threads,
            order: vec![0, 1, 2, 3, 4],
            screen: vec![
                quad(4.0, 6.5, 50.0, 70.0),
                quad(10.0, 3.0, 60.0, 150.0),
                quad(0.0, 100.2, 64.0, 140.0),
                quad(20.0, 40.0, 40.0, 190.0),
                quad(30.0, 170.0, 63.0, 199.0),
            ],
            ..Scratch::default()
        };
        s.rows = s.screen.iter().map(|v| mesh_rows(v)).collect();
        s.cols = s.screen.iter().map(|v| mesh_cols(v)).collect();
        let mut px = vec![[0.1, 0.2, 0.3, 1.0]; w * h];
        let st = s.paint(&mut px, w, h, &views, &textures);
        (px, st)
    }

    #[test]
    fn bands_paint_the_same_pixels_as_one_band() {
        let (one, st1) = scene(1, 64, 200);
        assert!(st1[0].pixels > 64 * 100);
        assert!(st1[0].masks_built >= 1);
        for threads in [2, 3, 4, 16] {
            let (many, st) = scene(threads, 64, 200);
            assert_eq!(st.len(), band_count(200, threads));
            assert_eq!(one, many, "threads {threads}");
            assert_eq!(st.iter().map(|b| b.pixels).sum::<usize>(), st1[0].pixels);
        }
    }

    #[test]
    fn reused_masks_match_fresh_after_moving() {
        let textures = vec![tex()];
        let view = |masks: &'static [i32]| MeshView {
            visible: true,
            opacity: 1.0,
            texture: 0,
            indices: &QUAD,
            masks,
            opaque: &[],
            inverted: false,
            blend: Blend::Normal,
            multiply: [1.0; 3],
            screen: [0.0; 3],
        };
        let views = vec![view(&[]), view(&[0]), view(&[]), view(&[2])];
        let frame = |s: &mut Scratch, t: f32| {
            s.order = vec![0, 1, 2, 3];
            s.screen = vec![
                quad(2.0, 10.0 + t, 40.0, 60.0 + t),
                quad(0.0, 0.0, 64.0, 200.0),
                quad(5.0, 150.0 - t, 60.0, 190.0 - t),
                quad(0.0, 0.0, 64.0, 200.0),
            ];
            s.rows = s.screen.iter().map(|v| mesh_rows(v)).collect();
            s.cols = s.screen.iter().map(|v| mesh_cols(v)).collect();
        s.cols = s.screen.iter().map(|v| mesh_cols(v)).collect();
            let mut px = vec![[0.1, 0.2, 0.3, 1.0]; 64 * 200];
            s.paint(&mut px, 64, 200, &views, &textures);
            px
        };
        let mut kept = Scratch {
            threads: 3,
            ..Scratch::default()
        };
        for (k, t) in [0.0, 70.0, 13.5, 90.0].into_iter().enumerate() {
            if k == 2 {
                kept.threads = 2;
            }
            let mut fresh = Scratch {
                threads: kept.threads,
                ..Scratch::default()
            };
            assert_eq!(frame(&mut kept, t), frame(&mut fresh, t), "frame {k}");
        }
    }

    #[test]
    fn opaque_cover_skips_hidden_pixels_without_changing_them() {
        let solid = Texture {
            width: 2,
            height: 2,
            texels: vec![[0.3, 0.6, 0.9, 1.0]; 4],
        };
        let textures = vec![tex(), solid];
        static OPAQUE: [bool; 2] = [true, true];
        let run = |threads: usize, cover: bool| {
            let view = |texture: i32, masks: &'static [i32], blend: Blend, opacity: f32| MeshView {
                visible: true,
                opacity,
                texture,
                indices: &QUAD,
                masks,
                opaque: if cover && texture == 1 { &OPAQUE } else { &[] },
                inverted: false,
                blend,
                multiply: [0.9, 1.0, 0.8],
                screen: [0.1, 0.0, 0.0],
            };
            let views = vec![
                view(0, &[], Blend::Normal, 1.0),
                view(0, &[0], Blend::Normal, 0.8),
                view(0, &[], Blend::Additive, 0.5),
                view(1, &[], Blend::Normal, 1.0),
                view(0, &[], Blend::Multiplicative, 0.7),
                view(1, &[], Blend::Normal, 0.9),
                view(1, &[2], Blend::Normal, 1.0),
                view(0, &[], Blend::Normal, 1.0),
            ];
            let mut s = Scratch {
                threads,
                order: vec![0, 1, 2, 3, 4, 5, 6, 7],
                screen: vec![
                    quad(4.0, 6.5, 50.0, 70.0),
                    quad(10.0, 3.0, 60.0, 150.0),
                    quad(0.0, 100.2, 64.0, 140.0),
                    quad(8.3, 20.0, 55.7, 160.4),
                    quad(20.0, 40.0, 40.0, 190.0),
                    quad(0.0, 120.0, 64.0, 199.0),
                    quad(1.0, 1.0, 30.0, 199.0),
                    quad(30.0, 170.0, 63.0, 199.0),
                ],
                ..Scratch::default()
            };
            s.rows = s.screen.iter().map(|v| mesh_rows(v)).collect();
            s.cols = s.screen.iter().map(|v| mesh_cols(v)).collect();
        s.cols = s.screen.iter().map(|v| mesh_cols(v)).collect();
            let mut px = vec![[0.1, 0.2, 0.3, 1.0]; 64 * 200];
            let st = s.paint(&mut px, 64, 200, &views, &textures);
            (px, st.iter().map(|b| b.pixels).sum::<usize>())
        };
        let (plain, n_plain) = run(1, false);
        for threads in [1, 3] {
            let (covered, n) = run(threads, true);
            assert_eq!(plain, covered, "threads {threads}");
            assert!(n < n_plain);
        }
    }

    #[test]
    fn opaque_in_needs_every_nearby_texel_opaque() {
        let mut t = Texture {
            width: 8,
            height: 8,
            texels: vec![[1.0; 4]; 64],
        };
        assert!(t.opaque_in((0.2, 0.6), (0.2, 0.6)));
        t.texels[7 * 8 + 7][3] = 0.99;
        assert!(t.opaque_in((0.0, 0.4), (0.0, 0.4)));
        assert!(!t.opaque_in((0.7, 0.8), (0.7, 0.8)));
        assert!(!t.opaque_in((0.2, f32::NAN), (0.2, 0.3)));
    }

    #[test]
    fn clipped_masks_match_whole_canvas_masks() {
        use crate::raster::{draw_mask, draw_triangles, Canvas};
        let textures = vec![tex()];
        static M0: [i32; 1] = [0];
        static M02: [i32; 2] = [0, 2];
        let specs: Vec<(&'static [i32], bool, Vec<Vtx>)> = vec![
            (&[], false, quad(4.0, 6.5, 50.0, 70.0)),
            (&M0, false, quad(30.0, 20.0, 44.7, 90.6)),
            (&[], false, quad(10.0, 60.2, 25.0, 140.0)),
            (&M0, true, quad(1.5, 3.0, 20.0, 40.0)),
            (&M02, false, quad(12.0, 50.0, 49.8, 180.0)),
            (&M02, true, quad(40.0, 100.0, 50.6, 130.7)),
            (&M0, false, quad(0.0, 150.0, 64.0, 199.0)),
        ];
        let views: Vec<MeshView> = specs
            .iter()
            .map(|(masks, inv, _)| MeshView {
                visible: true,
                opacity: 0.9,
                texture: 0,
                indices: &QUAD,
                masks,
                opaque: &[],
                inverted: *inv,
                blend: Blend::Normal,
                multiply: [1.0; 3],
                screen: [0.0; 3],
            })
            .collect();
        let (w, h) = (64, 200);
        let mut want = Canvas::new(w, h);
        want.clear([0.1, 0.2, 0.3]);
        for (masks, inv, v) in &specs {
            let mut mask = vec![0.0f32; w * h];
            for &k in masks.iter() {
                draw_mask(&mut mask, w, h, &specs[k as usize].2, &QUAD, &textures[0]);
            }
            let p = Paint {
                texture: &textures[0],
                opacity: 0.9,
                multiply: [1.0; 3],
                screen: [0.0; 3],
                blend: Blend::Normal,
                mask: (!masks.is_empty()).then_some((&mask[..], *inv)),
                cover: None,
            };
            draw_triangles(&mut want, v, &QUAD, &p);
        }
        for threads in [1, 2, 4] {
            let mut s = Scratch {
                threads,
                order: (0..specs.len()).collect(),
                screen: specs.iter().map(|x| x.2.clone()).collect(),
                ..Scratch::default()
            };
            s.rows = s.screen.iter().map(|v| mesh_rows(v)).collect();
            s.cols = s.screen.iter().map(|v| mesh_cols(v)).collect();
            for _ in 0..2 {
                let mut px = vec![[0.1, 0.2, 0.3, 1.0]; w * h];
                s.paint(&mut px, w, h, &views, &textures);
                assert_eq!(px, want.px, "threads {threads}");
            }
        }
    }

    #[test]
    fn band_count_keeps_bands_tall_enough() {
        assert_eq!(band_count(800, 16), 16);
        assert_eq!(band_count(480, 16), 10);
        assert_eq!(band_count(40, 8), 1);
        assert_eq!(band_count(600, 0), 1);
    }

    #[test]
    fn mesh_rows_cover_the_rows_the_triangles_touch() {
        assert_eq!(mesh_rows(&quad(0.0, 6.5, 1.0, 70.2)), (6, 71));
        let (lo, hi) = mesh_rows(&[]);
        assert!(lo > hi);
    }
}
