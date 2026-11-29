use crate::raster::{draw_mask_band, draw_triangles_band, Band, Blend, Paint, Texture, Vtx};

pub(crate) const MIN_BAND_ROWS: usize = 48;

pub(crate) struct MeshView<'a> {
    pub visible: bool,
    pub opacity: f32,
    pub texture: i32,
    pub indices: &'a [u16],
    pub masks: &'a [i32],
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
    pub masks: Vec<Vec<f32>>,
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
    let (lo, hi) = v
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p.y), hi.max(p.y))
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
        self.masks.resize_with(bands, Vec::new);
        let shared = Shared {
            order: &self.order,
            views,
            screen: &self.screen,
            rows: &self.rows,
            textures,
            width,
        };
        let mut jobs = px
            .chunks_mut(width * band_h)
            .zip(self.masks.iter_mut())
            .enumerate()
            .map(|(k, (chunk, mask))| {
                let y0 = k * band_h;
                let y1 = (y0 + band_h).min(height);
                mask.resize(width * (y1 - y0), 0.0);
                (
                    Band {
                        px: chunk,
                        width,
                        y0,
                        y1,
                    },
                    mask,
                )
            });
        let Some(first) = jobs.next() else {
            return Vec::new();
        };
        std::thread::scope(|sc| {
            let hs: Vec<_> = jobs
                .map(|(band, mask)| sc.spawn(move || shared.band(band, mask)))
                .collect();
            let mut out = vec![shared.band(first.0, first.1)];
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
    textures: &'s [Texture],
    width: usize,
}

impl Shared<'_, '_> {
    fn band(&self, mut band: Band, mask_buf: &mut [f32]) -> BandStats {
        let mut st = BandStats::default();
        let (y0, y1) = (band.y0 as i64, band.y1 as i64);
        let mut mask_key: Option<&[i32]> = None;
        for &i in self.order {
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
                mask_buf.fill(0.0);
                for &mi in masks {
                    let Some(k) = usize::try_from(mi).ok().filter(|k| *k < self.views.len()) else {
                        continue;
                    };
                    let mm = &self.views[k];
                    if let Some(mt) = usize::try_from(mm.texture)
                        .ok()
                        .and_then(|t| self.textures.get(t))
                    {
                        draw_mask_band(
                            mask_buf,
                            self.width,
                            band.y0,
                            band.y1,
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
                    Some((mask_buf, m.inverted))
                },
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
