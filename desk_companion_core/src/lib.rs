//! 公式の Live2D Cubism Core（Live2D Proprietary Software License。このコードには含めない）を、
//! 公式のヘッダ（Core/include/Live2DCubismCore.h）の C の関数（csm*）だけで呼ぶ最小の包み。
//!
//! - Core のライブラリ（.so / .dylib）は実行のときに読み込む（組み立てに Core は要らない）
//! - 使う関数: csmGetVersion・csmGetLatestMocVersion・csmGetMocVersion・csmHasMocConsistency・csmReviveMocInPlace・
//!   csmGetSizeofModel・csmInitializeModelInPlace・csmUpdateModel・csmResetDrawableDynamicFlags・csmReadCanvasInfo、
//!   パラメータ（Count・Ids・Types・Minimum/Maximum/DefaultValues・Values・KeyCounts）、
//!   部品（PartCount・PartIds・PartOpacities）、描く部品（Count・Ids・ConstantFlags・DynamicFlags・DrawOrders・
//!   RenderOrders・Opacities・VertexCounts・VertexPositions・MultiplyColors・ScreenColors）
//!   r7 で足したもの: 描く部品の形の値（TextureIndices・IndexCounts・Indices・VertexUvs・MaskCounts・Masks）、
//!   PartOpacities への書き込み（動きの PartOpacity 用）
//! - 描かない（値を読むだけ）。描くのは作業者の CPU の描き手（desk_companion_l2d の raster）

use std::ffi::{c_char, c_float, c_int, c_uint, c_void, CStr};
use std::path::Path;

use libloading::Library;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct V2 {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct V4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

#[derive(Debug, Clone)]
pub struct CoreError(pub String);

/// 位置合わせ付きの置き場（Core の求める alignment のため）。
struct Aligned {
    ptr: *mut u8,
    layout: std::alloc::Layout,
}

impl Aligned {
    fn new(size: usize, align: usize) -> Result<Self, CoreError> {
        let layout = std::alloc::Layout::from_size_align(size.max(1), align)
            .map_err(|e| CoreError(e.to_string()))?;
        let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
        if ptr.is_null() {
            return Err(CoreError("置き場を取れない".into()));
        }
        Ok(Self { ptr, layout })
    }
}

impl Drop for Aligned {
    fn drop(&mut self) {
        unsafe { std::alloc::dealloc(self.ptr, self.layout) }
    }
}

type FnModel<T> = unsafe extern "C" fn(*const c_void) -> T;

/// パラメータの情報。
#[derive(Debug, Clone)]
pub struct ParamInfo {
    pub id: String,
    /// 0 = Normal、1 = BlendShape（ヘッダの csmParameterType）
    pub kind: i32,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub key_count: i32,
}

/// 描く部品 1 つの値（l2d_dump と同じ列で書くため）。
#[derive(Debug, Clone)]
pub struct DrawableRow {
    pub id: String,
    pub opacity: f32,
    pub draw_order: i32,
    pub render_order: i32,
    pub multiply: [f32; 3],
    pub screen: [f32; 3],
    pub constant_flags: u8,
    pub dynamic_flags: u8,
    pub vertices: Vec<[f32; 2]>,
}

/// 描く部品の、更新で変わらない値（テクスチャの番号・三角形の頂点の番号・UV・マスク・定数のフラグ）。
#[derive(Debug, Clone)]
pub struct StaticMesh {
    pub texture: i32,
    pub indices: Vec<u16>,
    pub uvs: Vec<[f32; 2]>,
    pub masks: Vec<i32>,
    pub constant_flags: u8,
}

impl StaticMesh {
    /// csmBlendAdditive
    pub fn additive(&self) -> bool {
        self.constant_flags & 1 != 0
    }
    /// csmBlendMultiplicative
    pub fn multiplicative(&self) -> bool {
        self.constant_flags & 2 != 0
    }
    /// csmIsInvertedMask
    pub fn inverted_mask(&self) -> bool {
        self.constant_flags & 8 != 0
    }
}

/// 毎コマ変わる値（ID の文字列を作らない軽い形。描く用）。
#[derive(Debug, Clone, Default)]
pub struct DynRow {
    pub visible: bool,
    pub opacity: f32,
    pub render_order: i32,
    pub multiply: [f32; 3],
    pub screen: [f32; 3],
    pub vertices: Vec<[f32; 2]>,
}

pub struct CoreModel {
    lib: Library,
    _moc_buf: Aligned,
    _model_buf: Aligned,
    model: *mut c_void,
    pub core_version: u32,
    pub latest_moc_version: u32,
    pub moc_version: u32,
    pub params: Vec<ParamInfo>,
    pub part_ids: Vec<String>,
    pub canvas: (V2, V2, f32),
}

unsafe extern "C" fn log_to_stderr(msg: *const c_char) {
    if !msg.is_null() {
        eprintln!(
            "[Core] {}",
            unsafe { CStr::from_ptr(msg) }.to_string_lossy().trim_end()
        );
    }
}

unsafe fn cstrs(p: *const *const c_char, n: usize) -> Vec<String> {
    (0..n)
        .map(|i| {
            unsafe { CStr::from_ptr(*p.add(i)) }
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

impl CoreModel {
    /// `core_lib` は Core の共有ライブラリ、`moc3` はモデルの moc3。
    pub fn load(core_lib: &Path, moc3: &Path) -> Result<Self, CoreError> {
        // Linux 用の Core は libm（powf など）を自分では結び付けていないので、先に libm を全体に見える形で読み込む。
        #[cfg(target_os = "linux")]
        {
            use libloading::os::unix::{Library as ULib, RTLD_GLOBAL, RTLD_NOW};
            if let Ok(m) = unsafe { ULib::open(Some("libm.so.6"), RTLD_NOW | RTLD_GLOBAL) } {
                std::mem::forget(m);
            }
        }
        let lib = unsafe { Library::new(core_lib) }
            .map_err(|e| CoreError(format!("Core を読めない: {e}")))?;
        // Core の知らせ（版の文など）は標準出力でなく標準エラーへ（csmSetLogFunction）。
        unsafe {
            if let Ok(set_log) = lib.get::<unsafe extern "C" fn(
                Option<unsafe extern "C" fn(*const c_char)>,
            )>(b"csmSetLogFunction\0")
            {
                set_log(Some(log_to_stderr));
            }
        }
        let bytes = std::fs::read(moc3).map_err(|e| CoreError(format!("moc3 を読めない: {e}")))?;
        let moc_buf = Aligned::new(bytes.len(), 64)?;
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), moc_buf.ptr, bytes.len()) };
        let size = bytes.len() as c_uint;
        unsafe {
            let get_version: libloading::Symbol<unsafe extern "C" fn() -> c_uint> =
                sym(&lib, b"csmGetVersion\0")?;
            let latest: libloading::Symbol<unsafe extern "C" fn() -> c_uint> =
                sym(&lib, b"csmGetLatestMocVersion\0")?;
            let moc_ver: libloading::Symbol<unsafe extern "C" fn(*const c_void, c_uint) -> c_uint> =
                sym(&lib, b"csmGetMocVersion\0")?;
            let consistent: libloading::Symbol<unsafe extern "C" fn(*mut c_void, c_uint) -> c_int> =
                sym(&lib, b"csmHasMocConsistency\0")?;
            let revive: libloading::Symbol<
                unsafe extern "C" fn(*mut c_void, c_uint) -> *mut c_void,
            > = sym(&lib, b"csmReviveMocInPlace\0")?;
            let sizeof_model: libloading::Symbol<unsafe extern "C" fn(*const c_void) -> c_uint> =
                sym(&lib, b"csmGetSizeofModel\0")?;
            let init: libloading::Symbol<
                unsafe extern "C" fn(*const c_void, *mut c_void, c_uint) -> *mut c_void,
            > = sym(&lib, b"csmInitializeModelInPlace\0")?;
            let core_version = get_version();
            let latest_moc_version = latest();
            let moc_version = moc_ver(moc_buf.ptr as *const c_void, size);
            if consistent(moc_buf.ptr as *mut c_void, size) != 1 {
                return Err(CoreError(
                    "moc3 の整合性の確かめが通らない（csmHasMocConsistency）".into(),
                ));
            }
            let moc = revive(moc_buf.ptr as *mut c_void, size);
            if moc.is_null() {
                return Err(CoreError("csmReviveMocInPlace が 0 を返した".into()));
            }
            let msize = sizeof_model(moc) as usize;
            let model_buf = Aligned::new(msize, 16)?;
            let model = init(moc, model_buf.ptr as *mut c_void, msize as c_uint);
            if model.is_null() {
                return Err(CoreError("csmInitializeModelInPlace が 0 を返した".into()));
            }
            let mut m = Self {
                lib,
                _moc_buf: moc_buf,
                _model_buf: model_buf,
                model,
                core_version,
                latest_moc_version,
                moc_version,
                params: Vec::new(),
                part_ids: Vec::new(),
                canvas: (V2::default(), V2::default(), 0.0),
            };
            m.read_static()?;
            Ok(m)
        }
    }

    unsafe fn f<T: Copy>(&self, name: &[u8]) -> Result<FnModel<T>, CoreError> {
        let s: libloading::Symbol<FnModel<T>> = unsafe { sym(&self.lib, name)? };
        Ok(*s)
    }

    unsafe fn read_static(&mut self) -> Result<(), CoreError> {
        unsafe {
            let m = self.model as *const c_void;
            let n = (self.f::<c_int>(b"csmGetParameterCount\0")?)(m) as usize;
            let ids = cstrs(
                (self.f::<*const *const c_char>(b"csmGetParameterIds\0")?)(m),
                n,
            );
            let types = (self.f::<*const c_int>(b"csmGetParameterTypes\0")?)(m);
            let mins = (self.f::<*const c_float>(b"csmGetParameterMinimumValues\0")?)(m);
            let maxs = (self.f::<*const c_float>(b"csmGetParameterMaximumValues\0")?)(m);
            let defs = (self.f::<*const c_float>(b"csmGetParameterDefaultValues\0")?)(m);
            let keys = (self.f::<*const c_int>(b"csmGetParameterKeyCounts\0")?)(m);
            self.params = ids
                .into_iter()
                .enumerate()
                .map(|(i, id)| ParamInfo {
                    id,
                    kind: *types.add(i),
                    min: *mins.add(i),
                    max: *maxs.add(i),
                    default: *defs.add(i),
                    key_count: *keys.add(i),
                })
                .collect();
            let pn = (self.f::<c_int>(b"csmGetPartCount\0")?)(m) as usize;
            self.part_ids = cstrs((self.f::<*const *const c_char>(b"csmGetPartIds\0")?)(m), pn);
            let read: libloading::Symbol<
                unsafe extern "C" fn(*const c_void, *mut V2, *mut V2, *mut f32),
            > = sym(&self.lib, b"csmReadCanvasInfo\0")?;
            let (mut a, mut b, mut c) = (V2::default(), V2::default(), 0.0f32);
            read(m, &mut a, &mut b, &mut c);
            self.canvas = (a, b, c);
        }
        Ok(())
    }

    /// パラメータの値を既定に戻す。
    pub fn reset(&mut self) -> Result<(), CoreError> {
        unsafe {
            let vals = (self.f::<*mut c_float>(b"csmGetParameterValues\0")?)(self.model);
            for (i, p) in self.params.iter().enumerate() {
                *vals.add(i) = p.default;
            }
            let po = (self.f::<*mut c_float>(b"csmGetPartOpacities\0")?)(self.model);
            for i in 0..self.part_ids.len() {
                *po.add(i) = 1.0;
            }
        }
        Ok(())
    }

    /// ID の値を置く（範囲の中に収める）。無い ID は false。
    pub fn set(&mut self, id: &str, v: f32) -> Result<bool, CoreError> {
        let Some(i) = self.params.iter().position(|p| p.id == id) else {
            return Ok(false);
        };
        let p = &self.params[i];
        unsafe {
            let vals = (self.f::<*mut c_float>(b"csmGetParameterValues\0")?)(self.model);
            *vals.add(i) = v.clamp(p.min, p.max);
        }
        Ok(true)
    }

    pub fn value(&self, id: &str) -> Option<f32> {
        let i = self.params.iter().position(|p| p.id == id)?;
        unsafe {
            let vals = (self.f::<*mut c_float>(b"csmGetParameterValues\0").ok()?)(self.model);
            Some(*vals.add(i))
        }
    }

    /// csmUpdateModel を呼ぶ（その前に動いた印を消す）。
    pub fn update(&mut self) -> Result<(), CoreError> {
        unsafe {
            let reset: libloading::Symbol<unsafe extern "C" fn(*mut c_void)> =
                sym(&self.lib, b"csmResetDrawableDynamicFlags\0")?;
            reset(self.model);
            let up: libloading::Symbol<unsafe extern "C" fn(*mut c_void)> =
                sym(&self.lib, b"csmUpdateModel\0")?;
            up(self.model);
        }
        Ok(())
    }

    /// パラメータの番号（無い ID は None）。
    pub fn param_index(&self, id: &str) -> Option<usize> {
        self.params.iter().position(|p| p.id == id)
    }

    /// 番号で値を置く（範囲の中に収める）。
    pub fn set_index(&mut self, i: usize, v: f32) -> Result<(), CoreError> {
        let Some(p) = self.params.get(i) else {
            return Ok(());
        };
        let v = v.clamp(p.min, p.max);
        unsafe {
            let vals = (self.f::<*mut c_float>(b"csmGetParameterValues\0")?)(self.model);
            *vals.add(i) = v;
        }
        Ok(())
    }

    /// r9: パラメータの値の並び（csmGetParameterValues。並びは `params` と同じ）を書き換えられる形で渡す。
    /// 範囲の中に収めるのは呼ぶ側（物理の出力は自分で最小・最大に収める）。
    pub fn values_mut(&mut self) -> Result<&mut [f32], CoreError> {
        let n = self.params.len();
        unsafe {
            let vals = (self.f::<*mut c_float>(b"csmGetParameterValues\0")?)(self.model);
            if vals.is_null() {
                return Err(CoreError("csmGetParameterValues が 0 を返した".into()));
            }
            // Core のモデルの領域（self が持つ）を指す。&mut self の間だけ使う
            Ok(std::slice::from_raw_parts_mut(vals, n))
        }
    }

    /// 部品（Part）の不透明度を置く。無い ID は false。
    pub fn set_part_opacity(&mut self, id: &str, v: f32) -> Result<bool, CoreError> {
        let Some(i) = self.part_ids.iter().position(|p| p == id) else {
            return Ok(false);
        };
        unsafe {
            let po = (self.f::<*mut c_float>(b"csmGetPartOpacities\0")?)(self.model);
            *po.add(i) = v.clamp(0.0, 1.0);
        }
        Ok(true)
    }

    /// 描く部品の ID（並びは csmGetDrawableIds のまま）。
    pub fn drawable_ids(&self) -> Result<Vec<String>, CoreError> {
        unsafe {
            let m = self.model as *const c_void;
            let n = (self.f::<c_int>(b"csmGetDrawableCount\0")?)(m) as usize;
            Ok(cstrs(
                (self.f::<*const *const c_char>(b"csmGetDrawableIds\0")?)(m),
                n,
            ))
        }
    }

    /// 描く部品の、更新で変わらない値を読む。
    pub fn static_meshes(&self) -> Result<Vec<StaticMesh>, CoreError> {
        unsafe {
            let m = self.model as *const c_void;
            let n = (self.f::<c_int>(b"csmGetDrawableCount\0")?)(m) as usize;
            let tex = (self.f::<*const c_int>(b"csmGetDrawableTextureIndices\0")?)(m);
            let ic = (self.f::<*const c_int>(b"csmGetDrawableIndexCounts\0")?)(m);
            let ix = (self.f::<*const *const u16>(b"csmGetDrawableIndices\0")?)(m);
            let vc = (self.f::<*const c_int>(b"csmGetDrawableVertexCounts\0")?)(m);
            let uv = (self.f::<*const *const V2>(b"csmGetDrawableVertexUvs\0")?)(m);
            let mc = (self.f::<*const c_int>(b"csmGetDrawableMaskCounts\0")?)(m);
            let mk = (self.f::<*const *const c_int>(b"csmGetDrawableMasks\0")?)(m);
            let cf = (self.f::<*const u8>(b"csmGetDrawableConstantFlags\0")?)(m);
            Ok((0..n)
                .map(|i| {
                    let k = *ic.add(i) as usize;
                    let p = *ix.add(i);
                    let nv = *vc.add(i) as usize;
                    let u = *uv.add(i);
                    let nm = *mc.add(i) as usize;
                    let q = *mk.add(i);
                    StaticMesh {
                        texture: *tex.add(i),
                        indices: if p.is_null() {
                            Vec::new()
                        } else {
                            (0..k).map(|j| *p.add(j)).collect()
                        },
                        uvs: if u.is_null() {
                            Vec::new()
                        } else {
                            (0..nv)
                                .map(|j| {
                                    let v = *u.add(j);
                                    [v.x, v.y]
                                })
                                .collect()
                        },
                        masks: if q.is_null() {
                            Vec::new()
                        } else {
                            (0..nm).map(|j| *q.add(j)).collect()
                        },
                        constant_flags: *cf.add(i),
                    }
                })
                .collect())
        }
    }

    /// 毎コマの値を `out` に読む（置き場を使い回す）。
    pub fn read_dynamic(&self, out: &mut Vec<DynRow>) -> Result<(), CoreError> {
        unsafe {
            let m = self.model as *const c_void;
            let n = (self.f::<c_int>(b"csmGetDrawableCount\0")?)(m) as usize;
            let df = (self.f::<*const u8>(b"csmGetDrawableDynamicFlags\0")?)(m);
            let rord = (self.f::<*const c_int>(b"csmGetRenderOrders\0")?)(m);
            let op = (self.f::<*const c_float>(b"csmGetDrawableOpacities\0")?)(m);
            let vc = (self.f::<*const c_int>(b"csmGetDrawableVertexCounts\0")?)(m);
            let vp = (self.f::<*const *const V2>(b"csmGetDrawableVertexPositions\0")?)(m);
            let mc = (self.f::<*const V4>(b"csmGetDrawableMultiplyColors\0")?)(m);
            let sc = (self.f::<*const V4>(b"csmGetDrawableScreenColors\0")?)(m);
            out.resize_with(n, DynRow::default);
            for (i, r) in out.iter_mut().enumerate() {
                r.visible = *df.add(i) & 1 != 0;
                r.opacity = *op.add(i);
                r.render_order = *rord.add(i);
                let mm = *mc.add(i);
                let ss = *sc.add(i);
                r.multiply = [mm.x, mm.y, mm.z];
                r.screen = [ss.x, ss.y, ss.z];
                let k = *vc.add(i) as usize;
                let p = *vp.add(i);
                r.vertices.clear();
                r.vertices.extend((0..k).map(|j| {
                    let v = *p.add(j);
                    [v.x, v.y]
                }));
            }
        }
        Ok(())
    }

    /// 描く部品の値をすべて読む。
    pub fn drawables(&self) -> Result<Vec<DrawableRow>, CoreError> {
        unsafe {
            let m = self.model as *const c_void;
            let n = (self.f::<c_int>(b"csmGetDrawableCount\0")?)(m) as usize;
            let ids = cstrs(
                (self.f::<*const *const c_char>(b"csmGetDrawableIds\0")?)(m),
                n,
            );
            let cf = (self.f::<*const u8>(b"csmGetDrawableConstantFlags\0")?)(m);
            let df = (self.f::<*const u8>(b"csmGetDrawableDynamicFlags\0")?)(m);
            let dord = (self.f::<*const c_int>(b"csmGetDrawableDrawOrders\0")?)(m);
            let rord = (self.f::<*const c_int>(b"csmGetRenderOrders\0")?)(m);
            let op = (self.f::<*const c_float>(b"csmGetDrawableOpacities\0")?)(m);
            let vc = (self.f::<*const c_int>(b"csmGetDrawableVertexCounts\0")?)(m);
            let vp = (self.f::<*const *const V2>(b"csmGetDrawableVertexPositions\0")?)(m);
            let mc = (self.f::<*const V4>(b"csmGetDrawableMultiplyColors\0")?)(m);
            let sc = (self.f::<*const V4>(b"csmGetDrawableScreenColors\0")?)(m);
            Ok(ids
                .into_iter()
                .enumerate()
                .map(|(i, id)| {
                    let k = *vc.add(i) as usize;
                    let p = *vp.add(i);
                    let verts = (0..k).map(|j| {
                        let v = *p.add(j);
                        [v.x, v.y]
                    });
                    let mm = *mc.add(i);
                    let ss = *sc.add(i);
                    DrawableRow {
                        id,
                        opacity: *op.add(i),
                        draw_order: *dord.add(i),
                        render_order: if rord.is_null() { -1 } else { *rord.add(i) },
                        multiply: [mm.x, mm.y, mm.z],
                        screen: [ss.x, ss.y, ss.z],
                        constant_flags: *cf.add(i),
                        dynamic_flags: *df.add(i),
                        vertices: verts.collect(),
                    }
                })
                .collect())
        }
    }
}

unsafe fn sym<'a, T>(
    lib: &'a Library,
    name: &[u8],
) -> Result<libloading::Symbol<'a, T>, CoreError> {
    unsafe { lib.get(name) }.map_err(|e| {
        CoreError(format!(
            "{} が無い: {e}",
            String::from_utf8_lossy(&name[..name.len() - 1])
        ))
    })
}

/// l2d_dump と同じ列の 1 行。draw_order は整数を小数 4 桁で書く。flags は「constant/dynamic」。
pub fn tsv_line(d: &DrawableRow) -> String {
    let v: Vec<String> = d
        .vertices
        .iter()
        .map(|p| format!("{:.5},{:.5}", p[0], p[1]))
        .collect();
    format!(
        "{}\t{:.4}\t{:.4}\t{}\t{:.4} {:.4} {:.4}\t{:.4} {:.4} {:.4}\t{}/{}\t{}\t{}",
        d.id,
        d.opacity,
        d.draw_order as f32,
        d.render_order,
        d.multiply[0],
        d.multiply[1],
        d.multiply[2],
        d.screen[0],
        d.screen[1],
        d.screen[2],
        d.constant_flags,
        d.dynamic_flags,
        d.vertices.len(),
        v.join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_core_is_an_error() {
        assert!(CoreModel::load(
            Path::new("/nonexistent/libLive2DCubismCore.so"),
            Path::new("/nonexistent/m.moc3")
        )
        .is_err());
    }

    #[test]
    fn tsv_has_same_columns_as_l2d_dump() {
        let d = DrawableRow {
            id: "A".into(),
            opacity: 1.0,
            draw_order: 500,
            render_order: 3,
            multiply: [1.0; 3],
            screen: [0.0; 3],
            constant_flags: 4,
            dynamic_flags: 1,
            vertices: vec![[0.5, -0.25]],
        };
        let l = tsv_line(&d);
        assert_eq!(l.split('\t').count(), 9);
        assert!(l.starts_with("A\t1.0000\t500.0000\t3\t"));
        assert!(l.ends_with("\t1\t0.50000,-0.25000"));
    }
}
