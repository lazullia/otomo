//! r150: 窓の背景画像（時間帯と部屋の暗さで切り替え・クロスフェード、`--background-dir`、既定オフ）。
//!
//! - 置き場の中の `morning.png` / `day.png` / `night.png` と `*-dark.png`（フォールバック `bright.png` / `dark.png` / 他時間帯 / 暗くする）を読む
//! - 窓の大きさ（`w × h`）に cover で合わせ、補間して 0RGB（`Vec<u32>`）として 1 枚ずつだけ持つ
//! - 出力用の `Vec<[f32; 4]>` は 1 面だけ持ち、目標が変わったときとフェード中だけ描き直す

use std::path::{Path, PathBuf};

/// r150: 背景の切り替え既定時間（ms）。0 で即切り替え。
pub const DEFAULT_FADE_MS: u64 = 1200;
/// r150: `*-dark.png`・`dark.png` が無いときの暗さ倍率。
pub const DEFAULT_DIM: f32 = 0.45;
/// r150: PNG 透過色の下地に使う既定の背景色（窓の背景と同じ）。
const DEFAULT_BG: [f32; 3] = [0.93, 0.95, 0.97];

/// r150: 時間帯（朝・昼・夜）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Morning,
    Day,
    Night,
}

impl Slot {
    pub fn label(self) -> &'static str {
        match self {
            Self::Morning => "朝",
            Self::Day => "昼",
            Self::Night => "夜",
        }
    }

    fn idx(self) -> usize {
        match self {
            Self::Morning => 0,
            Self::Day => 1,
            Self::Night => 2,
        }
    }

    fn base_name(self) -> &'static str {
        match self {
            Self::Morning => "morning.png",
            Self::Day => "day.png",
            Self::Night => "night.png",
        }
    }

    fn dark_name(self) -> &'static str {
        match self {
            Self::Morning => "morning-dark.png",
            Self::Day => "day-dark.png",
            Self::Night => "night-dark.png",
        }
    }
}

/// r150: 朝・昼・夜の切り替わる時（0〜23）。既定は 5, 10, 17。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayBands {
    pub morning_h: u8,
    pub day_h: u8,
    pub night_h: u8,
}

impl Default for DayBands {
    fn default() -> Self {
        Self {
            morning_h: 5,
            day_h: 10,
            night_h: 17,
        }
    }
}

impl DayBands {
    /// 地域の時（0〜23）から時間帯を返す。夜は `night_h..morning_h` で日付をまたぐ。
    pub fn slot(&self, hour: u8) -> Slot {
        let h = hour % 24;
        if self.morning_h < self.day_h && self.day_h < self.night_h {
            if h >= self.morning_h && h < self.day_h {
                Slot::Morning
            } else if h >= self.day_h && h < self.night_h {
                Slot::Day
            } else {
                Slot::Night
            }
        } else {
            let in_span = |start: u8, end: u8| -> bool {
                if start <= end {
                    h >= start && h < end
                } else {
                    h >= start || h < end
                }
            };
            if in_span(self.morning_h, self.day_h) {
                Slot::Morning
            } else if in_span(self.day_h, self.night_h) {
                Slot::Day
            } else {
                Slot::Night
            }
        }
    }

    /// `"5,10,17"` を読む（0..=23、重複なし、`morning_h < day_h < night_h`）。
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.split(',').map(|p| p.trim().parse::<u8>().ok());
        let morning_h = it.next()??;
        let day_h = it.next()??;
        let night_h = it.next()??;
        if it.next().is_some() {
            return None;
        }
        if morning_h < day_h && day_h < night_h && night_h <= 23 {
            Some(Self {
                morning_h,
                day_h,
                night_h,
            })
        } else {
            None
        }
    }
}

/// r150: 背景の読み込み・切り替え設定。
#[derive(Debug, Clone, PartialEq)]
pub struct BackdropCfg {
    pub dir: PathBuf,
    pub bands: DayBands,
    pub fade_ms: u64,
    pub dim: f32,
}

impl BackdropCfg {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            bands: DayBands::default(),
            fade_ms: DEFAULT_FADE_MS,
            dim: DEFAULT_DIM,
        }
    }
}

enum FadeFrom {
    Image(usize),
    Snapshot(Vec<[f32; 3]>),
}

struct Fade {
    from: FadeFrom,
    to_idx: usize,
    start_ms: u64,
}

/// r150: 読み込んだ背景画像と現在の描画状態。
pub struct Backdrop {
    bands: DayBands,
    fade_ms: u64,
    /// 重複を省いた 0RGB 画像の束。
    images: Vec<Vec<u32>>,
    /// `[朝明, 昼明, 夜明, 朝暗, 昼暗, 夜暗]` → `images` の番号。
    map: [usize; 6],
    current: Option<(Slot, bool)>,
    fade: Option<Fade>,
    /// 描画先の 1 面分の出力バッファ（alpha = 1.0）。
    out: Vec<[f32; 4]>,
}

fn key_idx(slot: Slot, dark: bool) -> usize {
    slot.idx() + if dark { 3 } else { 0 }
}

fn key_label(slot: Slot, dark: bool) -> String {
    format!(
        "{}・{}",
        slot.label(),
        if dark { "暗い" } else { "明るい" }
    )
}

impl Backdrop {
    /// 背景ディレクトリを読み込み、`w × h` に合わせて準備する。
    pub fn load(cfg: &BackdropCfg, w: usize, h: usize) -> Result<(Backdrop, Vec<String>), String> {
        if w == 0 || h == 0 {
            return Err("背景（r150）: 窓の大きさが 0".into());
        }
        if !cfg.dir.is_dir() {
            return Err(format!(
                "背景（r150）: ディレクトリが無い: {}",
                cfg.dir.display()
            ));
        }

        const NAMES: [&str; 8] = [
            "morning.png",
            "day.png",
            "night.png",
            "bright.png",
            "morning-dark.png",
            "day-dark.png",
            "night-dark.png",
            "dark.png",
        ];

        struct Loader<'a> {
            dir: &'a Path,
            w: usize,
            h: usize,
            images: Vec<Vec<u32>>,
            cache: [Option<Result<usize, ()>>; 8],
            notes: Vec<String>,
            read_errors: Vec<String>,
        }

        impl<'a> Loader<'a> {
            fn file(&mut self, file_slot: usize) -> Option<usize> {
                if let Some(res) = self.cache[file_slot] {
                    return res.ok();
                }
                let name = NAMES[file_slot];
                let path = self.dir.join(name);
                if !path.is_file() {
                    self.cache[file_slot] = Some(Err(()));
                    return None;
                }
                match load_png_cover(&path, self.w, self.h) {
                    Ok(px) => {
                        let idx = self.images.len();
                        self.images.push(px);
                        self.cache[file_slot] = Some(Ok(idx));
                        Some(idx)
                    }
                    Err(e) => {
                        self.notes
                            .push(format!("背景（r150）: {name} を読めないため飛ばす: {e}"));
                        self.read_errors.push(e);
                        self.cache[file_slot] = Some(Err(()));
                        None
                    }
                }
            }
        }

        let mut loader = Loader {
            dir: &cfg.dir,
            w,
            h,
            images: Vec::new(),
            cache: [None; 8],
            notes: Vec::new(),
            read_errors: Vec::new(),
        };

        // 明るい絵の解決: <slot>.png -> bright.png -> day/morning/night の順
        let mut base_resolved: [(usize, String); 3] = [
            (0, String::new()),
            (0, String::new()),
            (0, String::new()),
        ];
        let slots = [Slot::Morning, Slot::Day, Slot::Night];
        for (si, &slot) in slots.iter().enumerate() {
            let own_idx = slot.idx();
            let chosen = if let Some(idx) = loader.file(own_idx) {
                Some((idx, slot.base_name().to_string()))
            } else if let Some(idx) = loader.file(3) {
                Some((idx, "bright.png（フォールバック）".to_string()))
            } else {
                let mut found = None;
                for other in [Slot::Day, Slot::Morning, Slot::Night] {
                    if let Some(idx) = loader.file(other.idx()) {
                        found = Some((
                            idx,
                            format!("{}（フォールバック）", other.base_name()),
                        ));
                        break;
                    }
                }
                found
            };
            let Some((idx, desc)) = chosen else {
                let detail = if loader.read_errors.is_empty() {
                    "使える PNG が 1 枚も無い".to_string()
                } else {
                    loader.read_errors.join("; ")
                };
                return Err(format!(
                    "背景（r150）: {}: {detail}",
                    cfg.dir.display()
                ));
            };
            base_resolved[si] = (idx, desc);
        }

        // 暗い絵の解決: <slot>-dark.png -> dark.png -> その時間帯の明るい絵を暗くする
        let mut dark_cache: Vec<Option<usize>> = vec![None; loader.images.len()];
        let mut dark_resolved: [(usize, String); 3] = [
            (0, String::new()),
            (0, String::new()),
            (0, String::new()),
        ];
        for (si, &slot) in slots.iter().enumerate() {
            let own_dark = 4 + slot.idx();
            let (idx, desc) = if let Some(idx) = loader.file(own_dark) {
                (idx, slot.dark_name().to_string())
            } else if let Some(idx) = loader.file(7) {
                (idx, "dark.png（フォールバック）".to_string())
            } else {
                let base_idx = base_resolved[si].0;
                let darkened_idx = if let Some(cached) = dark_cache[base_idx] {
                    cached
                } else {
                    let darkened = darken_0rgb(&loader.images[base_idx], cfg.dim);
                    let new_idx = loader.images.len();
                    loader.images.push(darkened);
                    dark_cache[base_idx] = Some(new_idx);
                    new_idx
                };
                (
                    darkened_idx,
                    format!(
                        "{} を暗く（dim={:.2}）",
                        base_resolved[si].1,
                        cfg.dim.clamp(0.0, 1.0)
                    ),
                )
            };
            dark_resolved[si] = (idx, desc);
        }

        let map = [
            base_resolved[0].0,
            base_resolved[1].0,
            base_resolved[2].0,
            dark_resolved[0].0,
            dark_resolved[1].0,
            dark_resolved[2].0,
        ];

        let mut notes = loader.notes;
        notes.push(format!(
            "背景（r150）: {}（{}×{}、画像 {} 枚、時間帯 {}/{}/{} 時、フェード {} ms）",
            cfg.dir.display(),
            w,
            h,
            loader.images.len(),
            cfg.bands.morning_h,
            cfg.bands.day_h,
            cfg.bands.night_h,
            cfg.fade_ms
        ));
        for (si, &slot) in slots.iter().enumerate() {
            notes.push(format!(
                "背景（r150）: {} = 明るい: {} / 暗い: {}",
                slot.label(),
                base_resolved[si].1,
                dark_resolved[si].1
            ));
        }

        Ok((
            Backdrop {
                bands: cfg.bands,
                fade_ms: cfg.fade_ms,
                images: loader.images,
                map,
                current: None,
                fade: None,
                out: vec![[0.0, 0.0, 0.0, 1.0]; w * h],
            },
            notes,
        ))
    }

    /// 今の時刻（地域の時 0〜23）と部屋の暗さに合わせて背景を 1 歩進める。
    /// 目標が変わったときだけ日本語の記録行を返す。
    pub fn step(&mut self, now_ms: u64, hour: u8, dark: bool) -> Option<String> {
        let slot = self.bands.slot(hour);
        let target = (slot, dark);
        let target_idx = self.map[key_idx(slot, dark)];

        let Some(prev) = self.current else {
            self.current = Some(target);
            self.fade = None;
            write_0rgb(&self.images[target_idx], &mut self.out);
            return Some(format!("背景（r150）: {}", key_label(slot, dark)));
        };

        if prev != target {
            self.current = Some(target);
            let note = format!(
                "背景（r150）: {} → {}",
                key_label(prev.0, prev.1),
                key_label(slot, dark)
            );
            let prev_idx = self.map[key_idx(prev.0, prev.1)];
            if self.fade_ms == 0 {
                self.fade = None;
                write_0rgb(&self.images[target_idx], &mut self.out);
                return Some(note);
            }
            let from = match self.fade.take() {
                Some(old) => {
                    let elapsed = now_ms.saturating_sub(old.start_ms);
                    if elapsed >= self.fade_ms {
                        FadeFrom::Image(old.to_idx)
                    } else {
                        let t = elapsed as f32 / self.fade_ms as f32;
                        blend_into(&old.from, &self.images, old.to_idx, t, &mut self.out);
                        let snap = self.out.iter().map(|p| [p[0], p[1], p[2]]).collect();
                        FadeFrom::Snapshot(snap)
                    }
                }
                None => {
                    if prev_idx == target_idx {
                        return Some(note);
                    }
                    FadeFrom::Image(prev_idx)
                }
            };
            self.fade = Some(Fade {
                from,
                to_idx: target_idx,
                start_ms: now_ms,
            });
            return Some(note);
        }

        if let Some(fade) = self.fade.as_ref() {
            let elapsed = now_ms.saturating_sub(fade.start_ms);
            if self.fade_ms == 0 || elapsed >= self.fade_ms {
                let to_idx = fade.to_idx;
                self.fade = None;
                write_0rgb(&self.images[to_idx], &mut self.out);
            } else {
                let t = elapsed as f32 / self.fade_ms as f32;
                blend_into(&fade.from, &self.images, fade.to_idx, t, &mut self.out);
            }
        }
        None
    }

    /// 描画先にそのまま渡せる RGBA（alpha 1.0）画素列。
    pub fn pixels(&self) -> &[[f32; 4]] {
        &self.out
    }

    /// 共有を省いて保持している画像の数（確かめ用）。
    pub fn unique_images(&self) -> usize {
        self.images.len()
    }
}

fn load_png_cover(path: &Path, dst_w: usize, dst_h: usize) -> Result<Vec<u32>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(file));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut rd = dec
        .read_info()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let buf_sz = rd
        .output_buffer_size()
        .ok_or_else(|| format!("{}: 画像の大きさが分からない", path.display()))?;
    let mut buf = vec![0u8; buf_sz];
    let info = rd
        .next_frame(&mut buf)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if info.bit_depth != png::BitDepth::Eight {
        return Err(format!(
            "{}: 8 bit に変換できない（{:?}）",
            path.display(),
            info.bit_depth
        ));
    }
    let sw = info.width as usize;
    let sh = info.height as usize;
    if sw == 0 || sh == 0 {
        return Err(format!("{}: 画像の大きさが 0", path.display()));
    }
    let raw = &buf[..info.buffer_size()];
    let rgb = normalize_to_rgb(raw, sw, sh, info.color_type)
        .ok_or_else(|| format!("{}: 未対応の色形式（{:?}）", path.display(), info.color_type))?;
    Ok(scale_cover_0rgb(&rgb, sw, sh, dst_w, dst_h))
}

fn composite_bg(c: u8, a: u8, bg_01: f32) -> u8 {
    let alpha = a as f32 / 255.0;
    let fg = c as f32 / 255.0;
    let v = fg * alpha + bg_01 * (1.0 - alpha);
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

fn normalize_to_rgb(
    raw: &[u8],
    sw: usize,
    sh: usize,
    color: png::ColorType,
) -> Option<Vec<u8>> {
    let npx = sw.checked_mul(sh)?;
    let mut out = Vec::with_capacity(npx * 3);
    match color {
        png::ColorType::Rgb => {
            if raw.len() < npx * 3 {
                return None;
            }
            out.extend_from_slice(&raw[..npx * 3]);
        }
        png::ColorType::Rgba => {
            if raw.len() < npx * 4 {
                return None;
            }
            for p in raw[..npx * 4].chunks_exact(4) {
                out.push(composite_bg(p[0], p[3], DEFAULT_BG[0]));
                out.push(composite_bg(p[1], p[3], DEFAULT_BG[1]));
                out.push(composite_bg(p[2], p[3], DEFAULT_BG[2]));
            }
        }
        png::ColorType::Grayscale => {
            if raw.len() < npx {
                return None;
            }
            for &g in &raw[..npx] {
                out.extend_from_slice(&[g, g, g]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            if raw.len() < npx * 2 {
                return None;
            }
            for p in raw[..npx * 2].chunks_exact(2) {
                out.push(composite_bg(p[0], p[1], DEFAULT_BG[0]));
                out.push(composite_bg(p[0], p[1], DEFAULT_BG[1]));
                out.push(composite_bg(p[0], p[1], DEFAULT_BG[2]));
            }
        }
        _ => return None,
    }
    Some(out)
}

fn scale_cover_0rgb(rgb: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u32> {
    let mut out = Vec::with_capacity(dw * dh);
    if sw == dw && sh == dh {
        for p in rgb[..dw * dh * 3].chunks_exact(3) {
            out.push(((p[0] as u32) << 16) | ((p[1] as u32) << 8) | (p[2] as u32));
        }
        return out;
    }
    let scale = (dw as f64 / sw as f64).max(dh as f64 / sh as f64);
    let sw_half = sw as f64 * 0.5;
    let sh_half = sh as f64 * 0.5;
    let dw_half = dw as f64 * 0.5;
    let dh_half = dh as f64 * 0.5;
    let max_x = (sw - 1) as f64;
    let max_y = (sh - 1) as f64;
    for dy in 0..dh {
        let sy = ((dy as f64 + 0.5 - dh_half) / scale + sh_half - 0.5).clamp(0.0, max_y);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = (sy - y0 as f64) as f32;
        let row0 = y0 * sw * 3;
        let row1 = y1 * sw * 3;
        for dx in 0..dw {
            let sx = ((dx as f64 + 0.5 - dw_half) / scale + sw_half - 0.5).clamp(0.0, max_x);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = (sx - x0 as f64) as f32;
            let i00 = row0 + x0 * 3;
            let i10 = row0 + x1 * 3;
            let i01 = row1 + x0 * 3;
            let i11 = row1 + x1 * 3;
            let sample_ch = |ch: usize| -> u32 {
                let a = rgb[i00 + ch] as f32;
                let b = rgb[i10 + ch] as f32;
                let d = rgb[i01 + ch] as f32;
                let e = rgb[i11 + ch] as f32;
                let top = a + (b - a) * tx;
                let bot = d + (e - d) * tx;
                (top + (bot - top) * ty).round().clamp(0.0, 255.0) as u32
            };
            out.push((sample_ch(0) << 16) | (sample_ch(1) << 8) | sample_ch(2));
        }
    }
    out
}

fn darken_0rgb(src: &[u32], dim: f32) -> Vec<u32> {
    let d = dim.clamp(0.0, 1.0);
    src.iter()
        .map(|&px| {
            let r = ((px >> 16) & 0xff) as f32;
            let g = ((px >> 8) & 0xff) as f32;
            let b = (px & 0xff) as f32;
            let r2 = (r * d * 1.00).round().clamp(0.0, 255.0) as u32;
            let g2 = (g * d * 0.92).round().clamp(0.0, 255.0) as u32;
            let b2 = (b * d * 0.85).round().clamp(0.0, 255.0) as u32;
            (r2 << 16) | (g2 << 8) | b2
        })
        .collect()
}

fn write_0rgb(src: &[u32], out: &mut [[f32; 4]]) {
    for (o, &px) in out.iter_mut().zip(src.iter()) {
        *o = [
            ((px >> 16) & 0xff) as f32 / 255.0,
            ((px >> 8) & 0xff) as f32 / 255.0,
            (px & 0xff) as f32 / 255.0,
            1.0,
        ];
    }
}

fn blend_into(
    from: &FadeFrom,
    images: &[Vec<u32>],
    to_idx: usize,
    t: f32,
    out: &mut [[f32; 4]],
) {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let to = &images[to_idx];
    match from {
        FadeFrom::Image(from_idx) => {
            let src = &images[*from_idx];
            for ((o, &a), &b) in out.iter_mut().zip(src.iter()).zip(to.iter()) {
                let ar = ((a >> 16) & 0xff) as f32 / 255.0;
                let ag = ((a >> 8) & 0xff) as f32 / 255.0;
                let ab = (a & 0xff) as f32 / 255.0;
                let br = ((b >> 16) & 0xff) as f32 / 255.0;
                let bg = ((b >> 8) & 0xff) as f32 / 255.0;
                let bb = (b & 0xff) as f32 / 255.0;
                *o = [ar * inv + br * t, ag * inv + bg * t, ab * inv + bb * t, 1.0];
            }
        }
        FadeFrom::Snapshot(src) => {
            for ((o, a), &b) in out.iter_mut().zip(src.iter()).zip(to.iter()) {
                let br = ((b >> 16) & 0xff) as f32 / 255.0;
                let bg = ((b >> 8) & 0xff) as f32 / 255.0;
                let bb = (b & 0xff) as f32 / 255.0;
                *o = [
                    a[0] * inv + br * t,
                    a[1] * inv + bg * t,
                    a[2] * inv + bb * t,
                    1.0,
                ];
            }
        }
    }
}


/// 時間帯と部屋の明るさに応じた、ルナ・こむぎ用の環境光ティント（RGB 倍率）。
pub fn ambient_tint(slot: Slot, dark: bool) -> [f32; 3] {
    if dark {
        return [0.68, 0.72, 0.84];
    }
    match slot {
        Slot::Morning => [1.01, 0.99, 0.96],
        Slot::Day => [1.0, 1.0, 1.0],
        Slot::Night => [1.0, 0.95, 0.88],
    }
}

/// 部屋の環境光ティントを背景フェードに合わせてなめらかに遷移させる。
#[derive(Debug, Clone)]
pub struct AmbientLight {
    current: [f32; 3],
    from: [f32; 3],
    target: [f32; 3],
    key: Option<(Slot, bool)>,
    fade_start: u64,
    fade_ms: u64,
}

impl Default for AmbientLight {
    fn default() -> Self {
        Self::new(DEFAULT_FADE_MS)
    }
}

impl AmbientLight {
    pub fn new(fade_ms: u64) -> Self {
        Self {
            current: [1.0; 3],
            from: [1.0; 3],
            target: [1.0; 3],
            key: None,
            fade_start: 0,
            fade_ms,
        }
    }

    pub fn step(&mut self, now_ms: u64, slot: Slot, dark: bool) -> [f32; 3] {
        let want = ambient_tint(slot, dark);
        if self.key != Some((slot, dark)) {
            if self.key.is_none() || self.fade_ms == 0 {
                self.current = want;
                self.from = want;
                self.target = want;
            } else {
                self.from = self.current;
                self.target = want;
                self.fade_start = now_ms;
            }
            self.key = Some((slot, dark));
            return self.current;
        }
        if self.current != self.target {
            let t = if self.fade_ms == 0 {
                1.0
            } else {
                (now_ms.saturating_sub(self.fade_start) as f32 / self.fade_ms as f32).clamp(0.0, 1.0)
            };
            let s = t * t * (3.0 - 2.0 * t);
            for i in 0..3 {
                self.current[i] = self.from[i] + (self.target[i] - self.from[i]) * s;
            }
            if t >= 1.0 {
                self.current = self.target;
            }
        }
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("dc-r150-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_png(
        dir: &Path,
        name: &str,
        w: u32,
        h: u32,
        color: png::ColorType,
        depth: png::BitDepth,
        data: &[u8],
    ) {
        let file = std::fs::File::create(dir.join(name)).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(color);
        enc.set_depth(depth);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(data).unwrap();
    }

    fn write_solid_rgb(dir: &Path, name: &str, w: u32, h: u32, rgb: [u8; 3]) {
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..(w * h) {
            data.extend_from_slice(&rgb);
        }
        write_png(
            dir,
            name,
            w,
            h,
            png::ColorType::Rgb,
            png::BitDepth::Eight,
            &data,
        );
    }

    fn approx(a: [f32; 4], b: [f32; 4], eps: f32) {
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            assert!(
                (x - y).abs() <= eps,
                "pixel mismatch at channel {i}: got {a:?}, expected {b:?}"
            );
        }
    }

    #[test]
    fn day_bands_slot_mapping_and_edges() {
        let d = DayBands::default();
        assert_eq!(d.slot(4), Slot::Night);
        assert_eq!(d.slot(5), Slot::Morning);
        assert_eq!(d.slot(9), Slot::Morning);
        assert_eq!(d.slot(10), Slot::Day);
        assert_eq!(d.slot(16), Slot::Day);
        assert_eq!(d.slot(17), Slot::Night);
        assert_eq!(d.slot(23), Slot::Night);
        assert_eq!(d.slot(0), Slot::Night);

        let c = DayBands::parse("6,12,20").unwrap();
        assert_eq!(c.slot(5), Slot::Night);
        assert_eq!(c.slot(6), Slot::Morning);
        assert_eq!(c.slot(11), Slot::Morning);
        assert_eq!(c.slot(12), Slot::Day);
        assert_eq!(c.slot(19), Slot::Day);
        assert_eq!(c.slot(20), Slot::Night);
        assert_eq!(c.slot(0), Slot::Night);
    }

    #[test]
    fn day_bands_parse_good_and_bad() {
        assert_eq!(
            DayBands::parse("5,10,17"),
            Some(DayBands {
                morning_h: 5,
                day_h: 10,
                night_h: 17,
            })
        );
        assert_eq!(
            DayBands::parse(" 0 , 8 , 23 "),
            Some(DayBands {
                morning_h: 0,
                day_h: 8,
                night_h: 23,
            })
        );
        for bad in [
            "",
            "5,10",
            "5,10,17,20",
            "5,5,17",
            "10,5,17",
            "5,17,10",
            "5,10,24",
            "a,b,c",
        ] {
            assert_eq!(DayBands::parse(bad), None, "{bad:?} は失敗するべき");
        }
    }

    #[test]
    fn fallback_chain_and_missing_dir() {
        let missing = std::env::temp_dir().join(format!("dc-r150-missing-{}", std::process::id()));
        assert!(Backdrop::load(&BackdropCfg::new(missing), 4, 4).is_err());

        let empty = TempDir::new("empty");
        assert!(Backdrop::load(&BackdropCfg::new(empty.0.clone()), 4, 4).is_err());

        // bright.png + dark.png だけ
        let bd_dir = TempDir::new("bright-dark");
        write_solid_rgb(&bd_dir.0, "bright.png", 2, 2, [200, 100, 50]);
        write_solid_rgb(&bd_dir.0, "dark.png", 2, 2, [20, 40, 60]);
        let (mut bd, notes) = Backdrop::load(&BackdropCfg::new(bd_dir.0.clone()), 2, 2).unwrap();
        assert_eq!(bd.unique_images(), 2);
        assert!(!notes.is_empty());
        assert!(bd.step(0, 7, false).is_some());
        approx(bd.pixels()[0], [200.0 / 255.0, 100.0 / 255.0, 50.0 / 255.0, 1.0], 1e-4);
        assert!(bd.step(10, 22, true).is_some());
        let mut cfg0 = BackdropCfg::new(bd_dir.0.clone());
        cfg0.fade_ms = 0;
        let (mut bd0, _) = Backdrop::load(&cfg0, 2, 2).unwrap();
        bd0.step(0, 7, false);
        bd0.step(10, 22, true);
        approx(bd0.pixels()[0], [20.0 / 255.0, 40.0 / 255.0, 60.0 / 255.0, 1.0], 1e-4);

        // day.png だけ → 全時間帯が day.png、暗い時は暖色寄りに dim 倍
        let day_dir = TempDir::new("only-day");
        write_solid_rgb(&day_dir.0, "day.png", 2, 2, [200, 200, 200]);
        let mut cfg_day = BackdropCfg::new(day_dir.0.clone());
        cfg_day.fade_ms = 0;
        let (mut bd_day, _) = Backdrop::load(&cfg_day, 2, 2).unwrap();
        assert_eq!(bd_day.unique_images(), 2);
        bd_day.step(0, 6, false);
        approx(bd_day.pixels()[0], [200.0 / 255.0, 200.0 / 255.0, 200.0 / 255.0, 1.0], 1e-4);
        bd_day.step(10, 6, true);
        let px = bd_day.pixels()[0];
        assert!(px[0] > px[1] && px[1] > px[2], "暖色寄り: {px:?}");
        assert!((px[0] - (200.0 * DEFAULT_DIM).round() / 255.0).abs() < 1e-4);
        assert_eq!(px[3], 1.0);
    }

    #[test]
    fn png_formats_normalize_to_rgb() {
        let dir = TempDir::new("formats");
        // RGBA8 (alpha=0 は既定背景色 0.93,0.95,0.97 に合成される)
        write_png(
            &dir.0,
            "day.png",
            1,
            1,
            png::ColorType::Rgba,
            png::BitDepth::Eight,
            &[10, 20, 30, 0],
        );
        // Grayscale 8-bit
        write_png(
            &dir.0,
            "morning.png",
            1,
            1,
            png::ColorType::Grayscale,
            png::BitDepth::Eight,
            &[120],
        );
        // GrayscaleAlpha 8-bit (alpha=255)
        write_png(
            &dir.0,
            "night.png",
            1,
            1,
            png::ColorType::GrayscaleAlpha,
            png::BitDepth::Eight,
            &[80, 255],
        );
        // 16-bit RGB (big-endian)
        write_png(
            &dir.0,
            "day-dark.png",
            1,
            1,
            png::ColorType::Rgb,
            png::BitDepth::Sixteen,
            &[0xff, 0xff, 0x00, 0x00, 0x80, 0x00],
        );
        let mut cfg = BackdropCfg::new(dir.0.clone());
        cfg.fade_ms = 0;
        let (mut bd, _) = Backdrop::load(&cfg, 2, 2).unwrap();
        bd.step(0, 12, false);
        approx(bd.pixels()[0], [237.0 / 255.0, 242.0 / 255.0, 247.0 / 255.0, 1.0], 1e-4);
        bd.step(1, 7, false);
        approx(bd.pixels()[0], [120.0 / 255.0, 120.0 / 255.0, 120.0 / 255.0, 1.0], 1e-4);
        bd.step(2, 20, false);
        approx(bd.pixels()[0], [80.0 / 255.0, 80.0 / 255.0, 80.0 / 255.0, 1.0], 1e-4);
        bd.step(3, 12, true);
        approx(bd.pixels()[0], [1.0, 0.0, 0.502, 1.0], 0.01);
    }

    #[test]
    fn cover_scaling_crops_center_and_sizes_output() {
        let dir = TempDir::new("cover");
        // 横長 8x4: 左2列・右2列を赤、中央4x4を緑
        let mut wide = Vec::with_capacity(8 * 4 * 3);
        for _y in 0..4 {
            for x in 0..8 {
                if (2..6).contains(&x) {
                    wide.extend_from_slice(&[0, 255, 0]);
                } else {
                    wide.extend_from_slice(&[255, 0, 0]);
                }
            }
        }
        write_png(
            &dir.0,
            "day.png",
            8,
            4,
            png::ColorType::Rgb,
            png::BitDepth::Eight,
            &wide,
        );
        // 縦長 4x8: 上2行・下2行を青、中央4x4を黄
        let mut tall = Vec::with_capacity(4 * 8 * 3);
        for y in 0..8 {
            for _x in 0..4 {
                if (2..6).contains(&y) {
                    tall.extend_from_slice(&[255, 255, 0]);
                } else {
                    tall.extend_from_slice(&[0, 0, 255]);
                }
            }
        }
        write_png(
            &dir.0,
            "night.png",
            4,
            8,
            png::ColorType::Rgb,
            png::BitDepth::Eight,
            &tall,
        );
        let mut cfg = BackdropCfg::new(dir.0.clone());
        cfg.fade_ms = 0;
        let (mut bd, _) = Backdrop::load(&cfg, 4, 4).unwrap();
        bd.step(0, 12, false);
        assert_eq!(bd.pixels().len(), 16);
        for p in bd.pixels() {
            approx(*p, [0.0, 1.0, 0.0, 1.0], 1e-4);
        }
        bd.step(1, 20, false);
        assert_eq!(bd.pixels().len(), 16);
        for p in bd.pixels() {
            approx(*p, [1.0, 1.0, 0.0, 1.0], 1e-4);
        }
    }

    #[test]
    fn crossfade_midpoint_end_idle_and_retarget_mid_fade() {
        let dir = TempDir::new("fade");
        write_solid_rgb(&dir.0, "day.png", 2, 2, [0, 0, 0]);
        write_solid_rgb(&dir.0, "night.png", 2, 2, [255, 0, 0]);
        write_solid_rgb(&dir.0, "day-dark.png", 2, 2, [0, 0, 255]);

        let mut cfg = BackdropCfg::new(dir.0.clone());
        cfg.fade_ms = 1000;
        let (mut bd, _) = Backdrop::load(&cfg, 2, 2).unwrap();

        // 初回は即表示
        let first = bd.step(0, 12, false).unwrap();
        assert!(first.contains("昼・明るい"), "{first}");
        approx(bd.pixels()[0], [0.0, 0.0, 0.0, 1.0], 1e-4);

        // 目標変化なしで idle → 何も変わらず None
        let before = bd.pixels().to_vec();
        assert_eq!(bd.step(50, 12, false), None);
        assert_eq!(bd.pixels(), before.as_slice());

        // 昼・明るい → 夜・明るい（100..1100 ms）
        let line = bd.step(100, 20, false).unwrap();
        assert_eq!(line, "背景（r150）: 昼・明るい → 夜・明るい");
        approx(bd.pixels()[0], [0.0, 0.0, 0.0, 1.0], 1e-4);

        // 中間点（600 ms = 経過 500 ms）
        assert_eq!(bd.step(600, 20, false), None);
        approx(bd.pixels()[0], [0.5, 0.0, 0.0, 1.0], 1e-4);

        // 終点（1100 ms = 経過 1000 ms）
        assert_eq!(bd.step(1100, 20, false), None);
        approx(bd.pixels()[0], [1.0, 0.0, 0.0, 1.0], 1e-4);

        // フェード終了後の idle 呼び出しは出力を変えない
        assert_eq!(bd.step(1500, 20, false), None);
        approx(bd.pixels()[0], [1.0, 0.0, 0.0, 1.0], 1e-4);

        // 夜・明るい → 昼・明るい を始めて、途中で 昼・暗い に切り替え直す
        assert!(bd.step(2000, 12, false).is_some());
        // 2500 ms で中間点 (0.5, 0.0, 0.0) → ここから 昼・暗い (0, 0, 1) へ 1000 ms フェード開始
        let retarget = bd.step(2500, 12, true).unwrap();
        assert_eq!(retarget, "背景（r150）: 昼・明るい → 昼・暗い");
        approx(bd.pixels()[0], [0.5, 0.0, 0.0, 1.0], 1e-4);

        // 3000 ms（新フェードの中間点）: (0.25, 0.0, 0.5, 1.0)
        assert_eq!(bd.step(3000, 12, true), None);
        approx(bd.pixels()[0], [0.25, 0.0, 0.5, 1.0], 1e-4);

        // 3500 ms（新フェードの終点）: (0.0, 0.0, 1.0, 1.0)
        assert_eq!(bd.step(3500, 12, true), None);
        approx(bd.pixels()[0], [0.0, 0.0, 1.0, 1.0], 1e-4);
    }

    #[test]
    fn ambient_light_tints_and_fades_smoothly() {
        assert_eq!(ambient_tint(Slot::Day, false), [1.0, 1.0, 1.0]);
        assert!(ambient_tint(Slot::Night, false)[2] < ambient_tint(Slot::Night, false)[0]);
        assert!(ambient_tint(Slot::Day, true)[0] < 0.75);

        let mut al = AmbientLight::new(1000);
        assert_eq!(al.step(0, Slot::Day, false), [1.0, 1.0, 1.0]);
        let start = al.step(100, Slot::Day, true);
        assert_eq!(start, [1.0, 1.0, 1.0]);
        let mid = al.step(600, Slot::Day, true);
        assert!(mid[0] > 0.75 && mid[0] < 0.95, "{mid:?}");
        let end = al.step(1100, Slot::Day, true);
        assert_eq!(end, ambient_tint(Slot::Day, true));
    }
}
