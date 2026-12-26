//! 公式の Cubism Core（`desk_companion_core`。実行時に動的ロード）でモデルを読み、毎コマのパラメータを当てて `raster` で描く。
//!
//! - テクスチャは model3.json の Textures の PNG を png crate で読む
//! - 待機の動きは自前の `curves` で motion3.json を読んで当てる
//! - 物理（physics3.json）は `physics` でメタ情報のみ読む（Live2D Open Software License の Framework 物理計算は公開版に含めない）

use std::path::Path;
use std::time::Instant;

use desk_companion_core::{CoreModel, DynRow, StaticMesh};
pub use desk_companion_proto::look::Framing;

use crate::bands::{mesh_cols, mesh_rows, MeshView, Scratch};
use crate::curves::{CurveMotion, Target};
use crate::params::{all_ids, ParamSet};
use crate::physics::Physics;
use crate::raster::{Blend, Canvas, Plate, Texture, Vtx};

/// 読み込みの記録（ログに書く事実）。
#[derive(Debug, Clone)]
pub struct LoadReport {
    pub load_ms: u128,
    pub texture_ms: u128,
    pub parameters: usize,
    pub drawables: usize,
    pub textures: Vec<(u32, u32)>,
    pub masked_drawables: usize,
    pub blend_counts: [usize; 3],
    pub missing_ids: Vec<&'static str>,
    pub ranges: Vec<(&'static str, f32, f32, f32)>,
    pub idle_motion: Option<(f32, bool)>,
    pub bounds: [f32; 4],
    /// physics3.json を読んだときの (グループの数, 出力の数, 確かめで見つかったこと)
    pub physics: Option<(usize, usize, Vec<String>)>,
    /// r9: 物理の計算でモデルに無かった ID の (入力の数, 出力の数)
    pub physics_missing: Option<(usize, usize)>,
}

pub struct L2dModel {
    m: CoreModel,
    ids: Vec<String>,
    statics: Vec<StaticMesh>,
    dynv: Vec<DynRow>,
    idle: Option<CurveMotion>,
    /// 動きの曲線と状態の ID の番号（毎コマ文字列で探さないため）
    idle_idx: Vec<Option<usize>>,
    set_idx: Vec<(&'static str, Option<usize>)>,
    physics: Option<Physics>,
    textures: Vec<Texture>,
    opaque: Vec<Vec<bool>>,
    bounds: [f32; 4],
    scratch: Scratch,
}

fn opaque_tris(st: &StaticMesh, textures: &[Texture]) -> Vec<bool> {
    let Some(tex) = usize::try_from(st.texture)
        .ok()
        .and_then(|t| textures.get(t))
    else {
        return Vec::new();
    };
    st.indices
        .chunks_exact(3)
        .map(|t| {
            let uv: Option<Vec<[f32; 2]>> =
                t.iter().map(|&k| st.uvs.get(k as usize).copied()).collect();
            let Some(uv) = uv else {
                return false;
            };
            let us = uv.iter().map(|p| p[0]);
            let vs = uv.iter().map(|p| 1.0 - p[1]);
            let lo_hi = |it: &mut dyn Iterator<Item = f32>| {
                it.fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)))
            };
            tex.opaque_in(lo_hi(&mut us.clone()), lo_hi(&mut vs.clone()))
        })
        .collect()
}

/// 1 コマの描画の記録。
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStats {
    pub update_us: u128,
    pub render_us: u128,
    pub drawn: usize,
    pub masks_built: usize,
    pub pixels: usize,
    pub threads: usize,
}

/// 描く部品 1 つの値（core_dump と同じ並びで書くため）。
#[derive(Debug, Clone, PartialEq)]
pub struct DrawableDump {
    pub id: String,
    pub opacity: f32,
    pub render_order: i32,
    pub multiply: [f32; 3],
    pub screen: [f32; 3],
    pub flags: u8,
    pub vertices: Vec<[f32; 2]>,
}

/// PNG（RGBA 8 bit）を読み、縦横 1/shrink のテクスチャにする。
fn read_png(p: &Path, shrink: u32) -> Result<Texture, String> {
    let dec = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(p).map_err(|e| format!("texture: {e}"))?,
    ));
    let mut rd = dec.read_info().map_err(|e| format!("texture: {e}"))?;
    let mut buf = vec![
        0u8;
        rd.output_buffer_size()
            .ok_or("texture: 大きさが分からない")?
    ];
    let info = rd
        .next_frame(&mut buf)
        .map_err(|e| format!("texture: {e}"))?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err(format!(
            "texture: RGBA 8 bit でない（{:?} {:?}）",
            info.color_type, info.bit_depth
        ));
    }
    Ok(Texture::from_rgba8(
        info.width,
        info.height,
        &buf[..info.buffer_size()],
        shrink,
    ))
}

impl L2dModel {
    /// `core_lib` は Core の .so / .dylib、`model3_json` はモデルの設定。`shrink` はテクスチャを縦横何分の 1 にして持つか。
    /// `idle_motion` は待機の動き（任意）。
    pub fn load(
        core_lib: &Path,
        model3_json: &Path,
        shrink: u32,
        idle_motion: Option<&Path>,
    ) -> Result<(Self, LoadReport), String> {
        let t0 = Instant::now();
        let text = std::fs::read_to_string(model3_json).map_err(|e| format!("model3: {e}"))?;
        let j: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("model3: {e}"))?;
        let dir = model3_json.parent().unwrap_or(Path::new("."));
        let moc = j["FileReferences"]["Moc"]
            .as_str()
            .ok_or("model3: Moc が無い")?;
        let mut m = CoreModel::load(core_lib, &dir.join(moc)).map_err(|e| e.0)?;
        let load_ms = t0.elapsed().as_millis();
        let t1 = Instant::now();
        // r8: テクスチャ（PNG）は 1 枚ずつ別のスレッドで読む（r7 では mocari より遅かった）
        let paths: Vec<std::path::PathBuf> = j["FileReferences"]["Textures"]
            .as_array()
            .map(|v| v.as_slice())
            .unwrap_or(&[])
            .iter()
            .map(|t| dir.join(t.as_str().unwrap_or("")))
            .collect();
        let textures: Vec<Texture> = std::thread::scope(|sc| {
            let hs: Vec<_> = paths
                .iter()
                .map(|p| sc.spawn(move || read_png(p, shrink)))
                .collect();
            hs.into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err("texture: 読むスレッドが止まった".into()))
                })
                .collect::<Result<Vec<_>, String>>()
        })?;
        let texture_ms = t1.elapsed().as_millis();
        let physics = match j["FileReferences"]["Physics"].as_str() {
            Some(p) => Some(Physics::load(&dir.join(p))?),
            None => None,
        };
        let idle = match idle_motion {
            Some(p) => Some(CurveMotion::load(p)?),
            None => None,
        };
        let idle_idx = idle
            .as_ref()
            .map(|mo| {
                mo.curves
                    .iter()
                    .map(|c| {
                        if c.target == Target::Parameter {
                            m.param_index(&c.id)
                        } else {
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut missing = Vec::new();
        let mut ranges = Vec::new();
        for id in all_ids() {
            match m.params.iter().find(|p| p.id == id) {
                Some(p) => ranges.push((id, p.min, p.max, p.default)),
                None => missing.push(id),
            }
        }
        m.reset().map_err(|e| e.0)?;
        m.update().map_err(|e| e.0)?;
        let statics = m.static_meshes().map_err(|e| e.0)?;
        let ids = m.drawable_ids().map_err(|e| e.0)?;
        let mut dynv = Vec::new();
        m.read_dynamic(&mut dynv).map_err(|e| e.0)?;
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for d in &dynv {
            for p in &d.vertices {
                b = [
                    b[0].min(p[0]),
                    b[1].min(p[1]),
                    b[2].max(p[0]),
                    b[3].max(p[1]),
                ];
            }
        }
        let opaque = statics.iter().map(|st| opaque_tris(st, &textures)).collect();
        let mut blend_counts = [0usize; 3];
        for st in &statics {
            blend_counts[if st.additive() {
                1
            } else if st.multiplicative() {
                2
            } else {
                0
            }] += 1;
        }
        let report = LoadReport {
            load_ms,
            texture_ms,
            parameters: m.params.len(),
            drawables: statics.len(),
            textures: textures.iter().map(|t| (t.width, t.height)).collect(),
            masked_drawables: statics.iter().filter(|s| !s.masks.is_empty()).count(),
            blend_counts,
            missing_ids: missing,
            ranges,
            idle_motion: idle.as_ref().map(|mo| (mo.duration, mo.looping)),
            bounds: b,
            physics: physics.as_ref().map(|p| {
                (
                    p.settings.len(),
                    p.settings.iter().map(|s| s.outputs.len()).sum(),
                    p.check(),
                )
            }),
            physics_missing: None,
        };
        Ok((
            Self {
                m,
                ids,
                statics,
                dynv,
                idle,
                idle_idx,
                set_idx: Vec::new(),
                physics,
                textures,
                opaque,
                bounds: b,
                scratch: Scratch {
                    threads: std::thread::available_parallelism()
                        .map(|n| n.get())
                        .unwrap_or(1)
                        .clamp(1, 16),
                    ..Scratch::default()
                },
            },
            report,
        ))
    }

    /// 読んだ physics3.json。
    pub fn physics(&self) -> Option<&Physics> {
        self.physics.as_ref()
    }

    /// 物理演算の切り替え（公開版では Live2D Framework 物理計算は同梱しないため no-op）。
    pub fn set_physics(&mut self, _on: bool) {}

    pub fn set_render_threads(&mut self, n: usize) {
        self.scratch.threads = n.clamp(1, 16);
    }

    pub fn physics_enabled(&self) -> bool {
        false
    }

    /// 振り子のリセット（公開版では no-op）。
    pub fn reset_physics(&mut self) {}

    /// オーバーレイ板に出す値。
    pub fn panel_info(&self) -> crate::panel::PanelInfo {
        crate::panel::PanelInfo {
            physics_present: false,
            physics_on: false,
            sway: 0.0,
            physics_us: 0,
            ..Default::default()
        }
    }

    /// 直前の `update` のうち物理の計算にかかった時間（µs）。
    pub fn last_physics_us(&self) -> u128 {
        0
    }

    /// 時間を dt 秒進め、既定に戻す → 待機の動き（上書き）→ 状態のパラメータ → 物理（r9）→ csmUpdateModel → 値を読む。
    pub fn update(&mut self, dt: f32, set: &ParamSet) -> u128 {
        let t0 = Instant::now();
        let _ = self.m.reset();
        if let Some(mo) = self.idle.as_mut() {
            mo.tick(dt);
            let t = mo.t;
            for (k, cv) in mo.curves.iter().enumerate() {
                match cv.target {
                    Target::Parameter => {
                        if let Some(Some(i)) = self.idle_idx.get(k) {
                            let _ = self.m.set_index(*i, cv.eval(t));
                        }
                    }
                    Target::PartOpacity => {
                        let _ = self.m.set_part_opacity(&cv.id, cv.eval(t));
                    }
                    Target::Other => {}
                }
            }
        }
        for (id, v) in &set.values {
            let i = match self.set_idx.iter().find(|(k, _)| k == id) {
                Some((_, i)) => *i,
                None => {
                    let i = self.m.param_index(id);
                    self.set_idx.push((id, i));
                    i
                }
            };
            if let Some(i) = i {
                let _ = self.m.set_index(i, *v);
            }
        }
        let _ = self.m.update();
        let _ = self.m.read_dynamic(&mut self.dynv);
        t0.elapsed().as_micros()
    }

    /// 描く部品ごとの値をすべて（確かめ用）。
    pub fn drawable_full(&self) -> Vec<DrawableDump> {
        self.dynv
            .iter()
            .zip(&self.ids)
            .zip(&self.statics)
            .map(|((d, id), st)| DrawableDump {
                id: id.clone(),
                opacity: if d.visible { d.opacity } else { 0.0 },
                render_order: d.render_order,
                multiply: d.multiply,
                screen: d.screen,
                flags: st.constant_flags,
                vertices: d.vertices.clone(),
            })
            .collect()
    }

    /// 今の値（ログ用）。
    pub fn value(&self, id: &str) -> Option<f32> {
        self.m.value(id)
    }

    fn place(&self, w: usize, h: usize, framing: Framing) -> (f32, f32, f32) {
        let [minx, miny, maxx, maxy] = self.bounds;
        let bh = match framing {
            Framing::Full => maxy - miny,
            Framing::Upper(r) => (maxy - miny) * r.clamp(0.05, 1.0),
        };
        let bw = maxx - minx;
        let s = match framing {
            Framing::Full => (w as f32 / bw).min(h as f32 / bh) * 0.96,
            Framing::Upper(_) => h as f32 / bh,
        };
        (s, (w as f32 - bw * s) * 0.5, (h as f32 - bh * s) * 0.5)
    }

    pub fn shown(&self) -> Vec<bool> {
        self.dynv
            .iter()
            .map(|d| d.visible && d.opacity > 0.5)
            .collect()
    }

    pub fn drawable_id(&self, i: usize) -> Option<&str> {
        self.ids.get(i).map(|s| s.as_str())
    }

    pub fn on_screen(&self, i: usize, w: usize, h: usize, framing: Framing) -> Vec<(f32, f32)> {
        let [minx, _, _, top] = self.bounds;
        let (s, ox, oy) = self.place(w, h, framing);
        self.dynv.get(i).map_or_else(Vec::new, |d| {
            d.vertices
                .iter()
                .map(|p| ((p[0] - minx) * s + ox, (top - p[1]) * s + oy))
                .collect()
        })
    }

    pub fn render(&mut self, c: &mut Canvas, bg: [f32; 3], framing: Framing) -> FrameStats {
        self.render_over(c, None, bg, framing)
    }

    pub fn render_over(
        &mut self,
        c: &mut Canvas,
        backdrop: Option<&[[f32; 4]]>,
        bg: [f32; 3],
        framing: Framing,
    ) -> FrameStats {
        let plate = backdrop.map(|px| Plate {
            px,
            w: c.width,
            h: c.height,
            x: 0,
            y: 0,
        });
        self.render_layered(c, plate, bg, framing, [0.0, 0.0])
    }

    pub fn render_layered(
        &mut self,
        c: &mut Canvas,
        backdrop: Option<Plate>,
        bg: [f32; 3],
        framing: Framing,
        shift: [f32; 2],
    ) -> FrameStats {
        self.render_layered_inner(c, backdrop, bg, framing, shift, false)
    }

    /// 前景カバレッジを `c.px[i][3]` に残しながら描く（環境光ティント用）。
    pub fn render_layered_fg_alpha(
        &mut self,
        c: &mut Canvas,
        backdrop: Option<Plate>,
        bg: [f32; 3],
        framing: Framing,
        shift: [f32; 2],
    ) -> FrameStats {
        self.render_layered_inner(c, backdrop, bg, framing, shift, true)
    }

    fn render_layered_inner(
        &mut self,
        c: &mut Canvas,
        backdrop: Option<Plate>,
        bg: [f32; 3],
        framing: Framing,
        shift: [f32; 2],
        fg_alpha: bool,
    ) -> FrameStats {
        let t0 = Instant::now();
        match backdrop {
            Some(p) if p.w == c.width && p.h == c.height && p.x == 0 && p.y == 0 => {
                if p.px.len() == c.px.len() {
                    c.fill_from(p.px);
                } else {
                    c.clear(bg);
                }
            }
            Some(p) => c.fill_plate(p, bg),
            None => c.clear(bg),
        }
        if fg_alpha {
            c.clear_alpha();
        }
        let [minx, _, _, top] = self.bounds;
        let (s, ox, oy) = self.place(c.width, c.height, framing);
        let (ox, oy) = (ox + shift[0], oy + shift[1]);
        let sc = &mut self.scratch;
        sc.order.clear();
        sc.order.extend(0..self.dynv.len());
        sc.order.sort_by_key(|&i| (self.dynv[i].render_order, i));
        sc.screen.resize_with(self.dynv.len(), Vec::new);
        sc.rows.clear();
        sc.cols.clear();
        for ((d, st), out) in self.dynv.iter().zip(&self.statics).zip(&mut sc.screen) {
            out.clear();
            out.extend(d.vertices.iter().zip(&st.uvs).map(|(p, uv)| Vtx {
                x: (p[0] - minx) * s + ox,
                y: (top - p[1]) * s + oy,
                u: uv[0],
                v: 1.0 - uv[1],
            }));
            sc.rows.push(mesh_rows(out));
            sc.cols.push(mesh_cols(out));
        }
        let views: Vec<MeshView> = self
            .dynv
            .iter()
            .zip(&self.statics)
            .zip(&self.opaque)
            .map(|((d, st), opaque)| MeshView {
                visible: d.visible,
                opacity: d.opacity,
                texture: st.texture,
                indices: &st.indices,
                masks: &st.masks,
                opaque,
                inverted: st.inverted_mask(),
                blend: if st.additive() {
                    Blend::Additive
                } else if st.multiplicative() {
                    Blend::Multiplicative
                } else {
                    Blend::Normal
                },
                multiply: d.multiply,
                screen: d.screen,
            })
            .collect();
        let drawn = views
            .iter()
            .filter(|m| m.visible && m.opacity > 0.001)
            .filter(|m| usize::try_from(m.texture).is_ok_and(|t| t < self.textures.len()))
            .count();
        let (width, height) = (c.width, c.height);
        let results = sc.paint(&mut c.px, width, height, &views, &self.textures);
        FrameStats {
            drawn,
            masks_built: results.iter().map(|r| r.masks_built).max().unwrap_or(0),
            pixels: results.iter().map(|r| r.pixels).sum(),
            threads: results.len(),
            render_us: t0.elapsed().as_micros(),
            ..FrameStats::default()
        }
    }
}
