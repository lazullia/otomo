//! 音の出口（cpal）。音声はメモリの中だけで扱い、ファイルに書かない（DC-ADR-3）。マイクは `listen`。

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, FromSample, SampleFormat, SizedSample, Stream, StreamConfig, SupportedBufferSize,
};
use desk_companion_proto::audio::{AudioBuffer, AudioError, AudioOut, StreamResampler};
use std::sync::atomic::AtomicBool;

/// 今の host の機器の一覧（id と、入力・出力のどちらに使えるか）。
pub fn list_devices() -> Vec<String> {
    let host = cpal::default_host();
    let mut out = vec![format!("host: {:?}", host.id())];
    if let Ok(devs) = host.devices() {
        for d in devs {
            let id = d
                .id()
                .map(|i| i.to_string())
                .unwrap_or_else(|e| format!("(id なし: {e})"));
            out.push(format!(
                "{id} in={} out={}",
                d.supports_input(),
                d.supports_output()
            ));
        }
    }
    out
}

/// 再生中の位置を読むための持ち手。drop すると止まる。
pub struct Playback {
    _stream: Sink,
    pos_frames: Arc<AtomicUsize>,
    total_frames: usize,
    rate: u32,
}

impl Playback {
    /// 機器に渡し終えた長さ（ms）。口の動きを音に合わせるのに使う。
    pub fn position_ms(&self) -> u64 {
        let f = self
            .pos_frames
            .load(Ordering::Relaxed)
            .min(self.total_frames);
        f as u64 * 1000 / self.rate as u64
    }
    pub fn duration_ms(&self) -> u64 {
        self.total_frames as u64 * 1000 / self.rate as u64
    }
    pub fn finished(&self) -> bool {
        self.pos_frames.load(Ordering::Relaxed) >= self.total_frames
    }
}

/// r136: `--out-buffer-frames` で受け付ける幅（フレーム）。これより小さい・大きい値は打ち間違いとみなして引数で断る
pub const OUT_BUFFER_MIN: u32 = 32;
pub const OUT_BUFFER_MAX: u32 = 8192;

/// r136: 頼むバッファの大きさを、受け付ける幅と機器の範囲（分かれば。`SupportedBufferSize::Range`）に収める。
/// 機器の範囲が壊れている（min > max）ときは機器の範囲を使わない
pub fn fit_buffer_frames(req: u32, range: Option<(u32, u32)>) -> u32 {
    let r = req.clamp(OUT_BUFFER_MIN, OUT_BUFFER_MAX);
    match range {
        Some((lo, hi)) if lo <= hi => r.clamp(lo, hi),
        _ => r,
    }
}

/// r136: ストリームを作れなかった（または鳴らし始められなかった）ときに次に試す大きさ。
/// `Fixed` で駄目なら `Default` で作り直す。`Default` で駄目ならあきらめる（今までどおり誤りを返す）
pub fn fallback_buffer(tried: BufferSize) -> Option<BufferSize> {
    match tried {
        BufferSize::Fixed(_) => Some(BufferSize::Default),
        BufferSize::Default => None,
    }
}

/// r136: 出口のバッファの 1 行（頼んだ値・既定に戻したか・コールバックで受け取ったフレーム数の最小〜最大）
pub fn buffer_text(
    asked: Option<u32>,
    fell_back: bool,
    cb: Option<(usize, usize)>,
    rate: u32,
) -> String {
    let asked = match asked {
        None => "頼まない（機器の既定）".to_string(),
        Some(n) if fell_back => format!("{n} フレームを頼んだが作れず機器の既定に戻した"),
        Some(n) => format!("{n} フレームを頼んだ"),
    };
    let used = match cb {
        Some((lo, hi)) => {
            let ms = |f: usize| f as f64 * 1000.0 / rate.max(1) as f64;
            format!(
                "コールバックで受け取ったのは {lo}〜{hi} フレーム（{:.1}〜{:.1} ms）",
                ms(lo),
                ms(hi)
            )
        }
        None => "まだ鳴らしていない".to_string(),
    };
    format!("出口のバッファ: {asked}。{used}")
}

/// 既定の出力の機器へ出す。
pub struct CpalOut {
    /// r180: None なら機器を開かない出口（`--audio-null`。確かめ用。声は実際の時間の速さで捨てる）
    device: Option<cpal::Device>,
    config: StreamConfig,
    format: SampleFormat,
    /// r136: 機器が受け付けるバッファの範囲（分かれば）
    range: Option<(u32, u32)>,
    /// r136: `--out-buffer-frames` で頼んだ値（収める前）。None なら今までどおり `BufferSize::Default`
    asked: Option<u32>,
    /// r136: `Fixed` で作れず `Default` に戻した（一度戻したら、この後に開く出口も `Default` で作る）
    fell_back: AtomicBool,
    /// r136: 戻したときの 1 行（まだ記録に書いていないもの。`take_note`）
    note: Mutex<Option<String>>,
    /// r136: コールバックで受け取ったフレーム数の最小・最大（この出口から開いた全部のストリーム）
    cb_min: Arc<AtomicUsize>,
    cb_max: Arc<AtomicUsize>,
}

impl CpalOut {
    pub fn open_default() -> Result<Self, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("出力の機器が無い")?;
        let sup = device.default_output_config().map_err(|e| e.to_string())?;
        let range = match sup.buffer_size() {
            SupportedBufferSize::Range { min, max } => Some((*min, *max)),
            SupportedBufferSize::Unknown => None,
        };
        Ok(Self {
            format: sup.sample_format(),
            config: sup.into(),
            device: Some(device),
            range,
            asked: None,
            fell_back: AtomicBool::new(false),
            note: Mutex::new(None),
            cb_min: Arc::new(AtomicUsize::new(usize::MAX)),
            cb_max: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// r180: 機器を開かない出口（`--audio-null`）。48 kHz・1 ch のつもりで、コールバックを 10 ms ごとに実際の時間の速さで呼ぶ
    pub fn open_null() -> Self {
        Self {
            device: None,
            config: StreamConfig {
                channels: 1,
                sample_rate: 48_000,
                buffer_size: BufferSize::Default,
            },
            format: SampleFormat::F32,
            range: None,
            asked: None,
            fell_back: AtomicBool::new(false),
            note: Mutex::new(None),
            cb_min: Arc::new(AtomicUsize::new(usize::MAX)),
            cb_max: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// r180: 機器（無ければ null の時計）へコールバックをつなぐ
    fn output<T: SizedSample + FromSample<f32> + Send + 'static>(
        &self,
        cfg: StreamConfig,
        mut cb: impl FnMut(&mut [T]) + Send + 'static,
    ) -> Result<Sink, String> {
        match &self.device {
            Some(d) => d
                .build_output_stream::<T, _, _>(
                    cfg,
                    move |data: &mut [T], _| cb(data),
                    |e| eprintln!("出力の誤り: {e}"),
                    None,
                )
                .map(Sink::Cpal)
                .map_err(|e| e.to_string()),
            None => Ok(Sink::null(cfg, move |d: &mut [T]| cb(d))),
        }
    }

    /// r136: 出口のバッファの大きさを頼む（`--out-buffer-frames`）。None なら何もしない（今までどおり `Default`）。
    /// この後に開く出口（`start`・`start_stream`）の全部に効く。記録に書く 1 行を返す
    pub fn set_buffer_frames(&mut self, req: Option<u32>) -> Option<String> {
        let n = req?;
        let fit = fit_buffer_frames(n, self.range);
        self.asked = Some(fit);
        self.config.buffer_size = BufferSize::Fixed(fit);
        let range = match self.range {
            Some((lo, hi)) => format!("機器の範囲 {lo}〜{hi} フレーム"),
            None => "機器の範囲は分からない".to_string(),
        };
        let fitted = if fit != n {
            format!("。範囲に収めて {fit} フレーム")
        } else {
            String::new()
        };
        Some(format!(
            "出口のバッファ: {n} フレームを頼む（{range}{fitted}、{:.1} ms）",
            fit as f64 * 1000.0 / self.config.sample_rate.max(1) as f64
        ))
    }

    /// r136: まだ記録に書いていない出口の知らせ（`Fixed` で作れず既定に戻した、など）
    pub fn take_note(&self) -> Option<String> {
        self.note.lock().unwrap().take()
    }

    /// r136: 頼んだ値・使われた値の 1 行（終わりのまとめに出す）
    pub fn buffer_line(&self) -> String {
        let lo = self.cb_min.load(Ordering::Relaxed);
        let hi = self.cb_max.load(Ordering::Relaxed);
        let cb = (lo != usize::MAX).then_some((lo, hi));
        buffer_text(
            self.asked,
            self.fell_back.load(Ordering::Relaxed),
            cb,
            self.config.sample_rate,
        )
    }

    /// r136: 今の設定でストリームを作って鳴らし始める。`Fixed` で駄目なら 1 度だけ `Default` で作り直し、
    /// 知らせ（日本語 1 行）を `take_note` に置く。一度戻したら、この後は初めから `Default` で作る
    fn open_with_fallback(
        &self,
        mut mk: impl FnMut(StreamConfig) -> Result<Sink, String>,
    ) -> Result<Sink, String> {
        let mut cfg = self.config;
        if self.fell_back.load(Ordering::Relaxed) {
            cfg.buffer_size = BufferSize::Default;
        }
        loop {
            let r = mk(cfg).and_then(|s| s.play().map(|_| s));
            match r {
                Ok(s) => return Ok(s),
                Err(e) => match fallback_buffer(cfg.buffer_size) {
                    Some(next) => {
                        if !self.fell_back.swap(true, Ordering::Relaxed) {
                            *self.note.lock().unwrap() = Some(format!(
                                "出口のバッファ: {:?} で作れない（{e}）。機器の既定で作り直す",
                                cfg.buffer_size
                            ));
                        }
                        cfg.buffer_size = next;
                    }
                    None => return Err(e),
                },
            }
        }
    }

    /// r136: コールバックで受け取ったフレーム数を覚える（最小・最大だけ）
    fn cb_meter(&self) -> impl Fn(usize) + Send + 'static {
        let (lo, hi) = (self.cb_min.clone(), self.cb_max.clone());
        move |n| {
            lo.fetch_min(n, Ordering::Relaxed);
            hi.fetch_max(n, Ordering::Relaxed);
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.config.sample_rate
    }

    pub fn describe(&self) -> String {
        format!(
            "{} {:?} {}Hz {}ch",
            match &self.device {
                Some(d) => d.id().map(|i| i.to_string()).unwrap_or_default(),
                None => "null（機器を開かない）".to_string(),
            },
            self.format,
            self.config.sample_rate,
            self.config.channels
        )
    }

    /// 再生を始め、すぐに返る。
    pub fn start(&self, buf: &AudioBuffer) -> Result<Playback, String> {
        let rate = self.config.sample_rate;
        let mono: Arc<Vec<f32>> = Arc::new(
            buf.resampled(rate)
                .samples()
                .iter()
                .map(|&s| s as f32 / i16::MAX as f32)
                .collect(),
        );
        let pos = Arc::new(AtomicUsize::new(0));
        let stream = self.open_with_fallback(|cfg| match self.format {
            SampleFormat::F32 => self.build::<f32>(cfg, mono.clone(), pos.clone()),
            SampleFormat::I16 => self.build::<i16>(cfg, mono.clone(), pos.clone()),
            SampleFormat::I32 => self.build::<i32>(cfg, mono.clone(), pos.clone()),
            SampleFormat::U16 => self.build::<u16>(cfg, mono.clone(), pos.clone()),
            other => Err(format!("扱っていない形式: {other:?}")),
        })?;
        Ok(Playback {
            _stream: stream,
            pos_frames: pos,
            total_frames: mono.len(),
            rate,
        })
    }

    fn build<T: SizedSample + FromSample<f32> + Send + 'static>(
        &self,
        cfg: StreamConfig,
        mono: Arc<Vec<f32>>,
        pos: Arc<AtomicUsize>,
    ) -> Result<Sink, String> {
        let ch = cfg.channels as usize;
        let meter = self.cb_meter();
        let mut tap = RemoteTap::new(cfg.sample_rate);
        self.output::<T>(cfg, move |data: &mut [T]| {
            meter(data.len() / ch.max(1));
            tap.begin();
            let mut p = pos.load(Ordering::Relaxed);
            for frame in data.chunks_mut(ch) {
                let v = tap.take(mono.get(p).copied().unwrap_or(0.0));
                for s in frame.iter_mut() {
                    *s = T::from_sample(v);
                }
                p += 1;
            }
            tap.end();
            pos.store(p, Ordering::Relaxed);
        })
    }
}

/// 作りながら鳴らすための持ち手（r5）。`push` で届いた分を足し、`finish` で終わりを知らせる。
/// 足りなくなったら（まだ届いていなければ）無音を出し、位置は進めない。drop すると止まる。
/// r21: 話している途中で、届いた声を鳴らし切って待った（無音を出した）区間の数え。届いた分は区切り（文）ごとなので、
/// ここで数える隙間は文と文の間（次の区切りの生成待ち）にあたる。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GapStats {
    /// 隙間の回数
    pub count: usize,
    /// 隙間の合計（フレーム）
    pub frames: usize,
    /// いちばん長い隙間（フレーム）
    pub max_frames: usize,
    /// 今の隙間の長さ（フレーム。隙間の途中でなければ 0）
    run: usize,
}

impl GapStats {
    /// 1 回の求めの結果を足す。`starved` はこの回に無音で埋めたフレーム数、`fed` は鳴らしたフレーム数。
    pub fn add(&mut self, fed: usize, starved: usize) {
        if starved == 0 {
            self.run = 0;
            return;
        }
        if self.run == 0 || fed > 0 {
            self.count += 1;
            self.run = 0;
        }
        self.run += starved;
        self.frames += starved;
        self.max_frames = self.max_frames.max(self.run);
    }
}


/// 再生済み（通算 `pos` より前）を `buf` の先頭から捨て、`origin` を進める。
/// 200 ms 分（`rate` の 1/5）たまってから動かす。容量が残りより十分大きければ縮める。
pub(crate) fn compact_play_buf(
    buf: &mut Vec<f32>,
    origin: usize,
    pos: usize,
    rate: usize,
    set_origin: impl FnOnce(usize),
) {
    let played = pos.saturating_sub(origin).min(buf.len());
    let thresh = (rate / 5).max(1);
    if played < thresh {
        return;
    }
    buf.drain(..played);
    let new_origin = origin + played;
    set_origin(new_origin);
    let slack = rate.max(1);
    let want = buf.len().saturating_add(slack);
    if buf.capacity() > want.saturating_mul(2) && buf.capacity() > want + slack {
        buf.shrink_to(want);
    }
}

pub struct StreamPlayback {
    _stream: Sink,
    gaps: Arc<Mutex<GapStats>>,
    buf: Arc<Mutex<Vec<f32>>>,
    /// 再生の通算位置（捨てた先頭を含む）
    pos_frames: Arc<AtomicUsize>,
    /// r170: `buf` の先頭が通算のこの位置（再生済みを捨てた分）
    origin: Arc<AtomicUsize>,
    first_sound: Arc<Mutex<Option<std::time::Instant>>>,
    underruns: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    resampler: StreamResampler,
    rate: u32,
    /// r79: 音量（f32 のビット。出口の中で 10 ms ほどかけて近づける）
    gain: Arc<AtomicU32>,
}

impl StreamPlayback {
    /// r79: 音量を変える（1.0 がそのまま。割り込みかどうかを決める間だけ下げる）
    pub fn set_gain(&self, g: f32) {
        self.gain
            .store(g.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// 届いた声を足す（`in_rate` は最初に渡したものと同じであること）。
    pub fn push(&mut self, samples: &[i16]) {
        let v = self.resampler.push(samples);
        self.buf.lock().unwrap().extend(v);
        self.compact();
    }
    /// もう届かないことを知らせる。
    pub fn finish(&self) {
        self.done.store(true, Ordering::Relaxed);
        self.compact();
    }
    pub fn position_ms(&self) -> u64 {
        self.compact();
        self.pos_frames.load(Ordering::Relaxed) as u64 * 1000 / self.rate as u64
    }
    /// 今までに届いた長さ（ms）。
    pub fn queued_ms(&self) -> u64 {
        self.compact();
        let origin = self.origin.load(Ordering::Relaxed);
        (origin + self.buf.lock().unwrap().len()) as u64 * 1000 / self.rate as u64
    }
    /// 再生の位置が 0 を超えた最初の時刻（機器へ最初の声を渡した時刻）。
    pub fn first_sound(&self) -> Option<std::time::Instant> {
        *self.first_sound.lock().unwrap()
    }
    /// 届く前に機器から求められ、無音で埋めた回数（話し始めた後、終わりを知らせる前だけ数える）。
    pub fn underruns(&self) -> usize {
        self.underruns.load(Ordering::Relaxed)
    }
    pub fn finished(&self) -> bool {
        self.compact();
        let origin = self.origin.load(Ordering::Relaxed);
        self.done.load(Ordering::Relaxed)
            && self.pos_frames.load(Ordering::Relaxed) >= origin + self.buf.lock().unwrap().len()
    }

    /// r170: 再生済みの標本を捨てる（通算の位置・届いた長さの数値はそのまま）。
    pub fn compact(&self) {
        let pos = self.pos_frames.load(Ordering::Relaxed);
        let mut b = self.buf.lock().unwrap();
        let origin = self.origin.load(Ordering::Relaxed);
        compact_play_buf(&mut b, origin, pos, self.rate as usize, |new_origin| {
            self.origin.store(new_origin, Ordering::Relaxed);
        });
    }
    /// r21: 文と文の間の隙間（回数・合計 ms・最長 ms）。
    pub fn gaps(&self) -> (usize, u64, u64) {
        let g = *self.gaps.lock().unwrap();
        let ms = |f: usize| f as u64 * 1000 / self.rate as u64;
        (g.count, ms(g.frames), ms(g.max_frames))
    }
}

/// `--discord-audio`: 通話の間は、出口のコールバックで作った声を Discord へ回し、機器には無音を書く。
/// コールバックの中で送るので、声は実際の時間の速さで届く（再生の位置・口の動きは家と同じに進む）
struct RemoteTap {
    rate: u32,
    on: bool,
    buf: Vec<f32>,
}

impl RemoteTap {
    fn new(rate: u32) -> Self {
        Self { rate, on: false, buf: Vec::new() }
    }
    fn begin(&mut self) {
        self.on = crate::discord_audio::active();
        self.buf.clear();
    }
    /// 機器へ書く値を返す（通話の間は 0）。
    fn take(&mut self, v: f32) -> f32 {
        if self.on {
            self.buf.push(v);
            0.0
        } else {
            v
        }
    }
    fn end(&mut self) {
        if self.on {
            if let Some(r) = crate::discord_audio::global() {
                r.tap(self.rate, &self.buf);
            }
            self.buf.fill(0.0);
        }
    }
}

fn remote_finish(stopped: bool) {
    if let Some(r) = crate::discord_audio::global() {
        r.finish(stopped);
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        // 先に止める（止めたあとのコールバックが、終わりの後に声を送らないように）
        self._stream.pause();
        remote_finish(!self.finished());
    }
}

impl Drop for StreamPlayback {
    fn drop(&mut self) {
        // 先に止める（止めたあとのコールバックが、終わりの後に声を送らないように）
        self._stream.pause();
        remote_finish(!self.finished());
    }
}

/// r180: 出口の実体。機器のストリームか、機器を開かない時計（`--audio-null`）
enum Sink {
    Cpal(Stream),
    Null {
        stop: Arc<AtomicBool>,
        go: Arc<AtomicBool>,
        th: Option<std::thread::JoinHandle<()>>,
    },
}

impl Sink {
    /// 10 ms ごとに、経った時間の分のフレームでコールバックを呼ぶ（`play` までは呼ばない）
    fn null<T: SizedSample + Send + 'static>(
        cfg: StreamConfig,
        mut cb: impl FnMut(&mut [T]) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let go = Arc::new(AtomicBool::new(false));
        let (st, g) = (stop.clone(), go.clone());
        let ch = (cfg.channels as usize).max(1);
        let rate = cfg.sample_rate.max(1) as u64;
        let th = std::thread::spawn(move || {
            let mut t0: Option<std::time::Instant> = None;
            let mut done: u64 = 0;
            let mut data: Vec<T> = Vec::new();
            while !st.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
                if !g.load(Ordering::Relaxed) {
                    continue;
                }
                let t = *t0.get_or_insert_with(std::time::Instant::now);
                let due = t.elapsed().as_micros() as u64 * rate / 1_000_000;
                let n = due.saturating_sub(done) as usize;
                if n == 0 {
                    continue;
                }
                data.clear();
                data.resize(n * ch, T::EQUILIBRIUM);
                cb(&mut data);
                done += n as u64;
            }
        });
        Sink::Null {
            stop,
            go,
            th: Some(th),
        }
    }

    fn play(&self) -> Result<(), String> {
        match self {
            Sink::Cpal(s) => s.play().map_err(|e| e.to_string()),
            Sink::Null { go, .. } => {
                go.store(true, Ordering::Relaxed);
                Ok(())
            }
        }
    }

    /// 止める。null は時計の糸が終わるまで待つ（止めた後にコールバックを呼ばないように）
    fn pause(&mut self) {
        match self {
            Sink::Cpal(s) => {
                let _ = s.pause();
            }
            Sink::Null { stop, th, .. } => {
                stop.store(true, Ordering::Relaxed);
                if let Some(h) = th.take() {
                    let _ = h.join();
                }
            }
        }
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        if let Sink::Null { .. } = self {
            self.pause();
        }
    }
}

/// r136: 作りながら鳴らすストリームと持ち手が分け合う値（`Default` で作り直すときにもう一度渡す）
#[derive(Clone)]
struct Shared {
    buf: Arc<Mutex<Vec<f32>>>,
    pos: Arc<AtomicUsize>,
    origin: Arc<AtomicUsize>,
    first: Arc<Mutex<Option<std::time::Instant>>>,
    under: Arc<AtomicUsize>,
    fin: Arc<AtomicBool>,
    gaps: Arc<Mutex<GapStats>>,
    gain: Arc<AtomicU32>,
}

impl CpalOut {
    /// 作りながら鳴らす形で出し始める。`in_rate` は届く声の標本化周波数。
    pub fn start_stream(&self, in_rate: u32) -> Result<StreamPlayback, String> {
        let buf = Arc::new(Mutex::new(Vec::<f32>::new()));
        let pos = Arc::new(AtomicUsize::new(0));
        let origin = Arc::new(AtomicUsize::new(0));
        let first = Arc::new(Mutex::new(None));
        let under = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let gaps = Arc::new(Mutex::new(GapStats::default()));
        let gain = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let sh = Shared {
            buf: buf.clone(),
            pos: pos.clone(),
            origin: origin.clone(),
            first: first.clone(),
            under: under.clone(),
            fin: done.clone(),
            gaps: gaps.clone(),
            gain: gain.clone(),
        };
        let stream = self.open_with_fallback(|cfg| match self.format {
            SampleFormat::F32 => self.build_stream::<f32>(cfg, sh.clone()),
            SampleFormat::I16 => self.build_stream::<i16>(cfg, sh.clone()),
            SampleFormat::I32 => self.build_stream::<i32>(cfg, sh.clone()),
            SampleFormat::U16 => self.build_stream::<u16>(cfg, sh.clone()),
            other => Err(format!("扱っていない形式: {other:?}")),
        })?;
        Ok(StreamPlayback {
            _stream: stream,
            gaps,
            buf,
            pos_frames: pos,
            origin,
            first_sound: first,
            underruns: under,
            done,
            resampler: StreamResampler::new(in_rate, self.config.sample_rate),
            rate: self.config.sample_rate,
            gain,
        })
    }

    fn build_stream<T: SizedSample + FromSample<f32> + Send + 'static>(
        &self,
        cfg: StreamConfig,
        sh: Shared,
    ) -> Result<Sink, String> {
        let Shared {
            buf,
            pos,
            origin,
            first,
            under,
            fin,
            gaps,
            gain,
        } = sh;
        let ch = cfg.channels as usize;
        // r79: 音量の近づけ方（1 標本ごと。10 ms ほど）
        let k: f32 = 1.0 - (-1.0f32 / (0.010 * cfg.sample_rate as f32)).exp();
        let mut cur = 1.0f32;
        let meter = self.cb_meter();
        let mut tap = RemoteTap::new(cfg.sample_rate);
        self.output::<T>(cfg, move |data: &mut [T]| {
            meter(data.len() / ch.max(1));
            tap.begin();
            let tgt = f32::from_bits(gain.load(Ordering::Relaxed));
            let b = buf.lock().unwrap();
            let orig = origin.load(Ordering::Relaxed);
            let mut p = pos.load(Ordering::Relaxed);
            let mut starved = false;
            let (mut fed, mut empty) = (0usize, 0usize);
            for frame in data.chunks_mut(ch) {
                let v = match p.checked_sub(orig).and_then(|i| b.get(i)).copied() {
                    Some(v) => {
                        p += 1;
                        fed += 1;
                        v
                    }
                    None => {
                        starved = true;
                        empty += 1;
                        0.0
                    }
                };
                cur += (tgt - cur) * k;
                let v = tap.take(v * cur);
                for s in frame.iter_mut() {
                    *s = T::from_sample(v);
                }
            }
            drop(b);
            tap.end();
            // r3 と同じ測り方: 再生の位置が 0 を超えた最初の時刻
            if p > 0 {
                let mut f = first.lock().unwrap();
                if f.is_none() {
                    *f = Some(std::time::Instant::now());
                }
            }
            if starved && p > 0 && !fin.load(Ordering::Relaxed) {
                under.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut g) = gaps.try_lock() {
                    g.add(fed, empty);
                }
            } else if let Ok(mut g) = gaps.try_lock() {
                g.add(fed, 0);
            }
            pos.store(p, Ordering::Relaxed);
        })
    }
}

impl AudioOut for CpalOut {
    /// 鳴らし終えるまで待つ。
    fn play(&mut self, buf: &AudioBuffer) -> Result<(), AudioError> {
        let pb = self.start(buf).map_err(|_| AudioError::Unavailable)?;
        while !pb.finished() {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(50));
        Ok(())
    }
}

#[cfg(test)]
mod gap_tests {
    use super::GapStats;

    #[test]
    fn gap_episodes_are_counted_once_per_run() {
        let mut g = GapStats::default();
        g.add(512, 0);
        g.add(100, 412); // 隙間の始まり
        g.add(0, 512); // 続き
        g.add(300, 0); // 戻った
        g.add(0, 512); // 2 回目
        g.add(512, 0);
        assert_eq!((g.count, g.frames, g.max_frames), (2, 1436, 924));
    }
}

#[cfg(test)]
mod play_queue_tests {
    use super::compact_play_buf;

    #[test]
    fn compact_drops_played_prefix_and_keeps_metrics() {
        let mut buf: Vec<f32> = (0..20_000).map(|i| i as f32).collect();
        let cap0 = buf.capacity();
        let mut origin = 0usize;
        let rate = 10_000;
        // 閾値未満では捨てない
        compact_play_buf(&mut buf, origin, 100, rate, |o| origin = o);
        assert_eq!(origin, 0);
        assert_eq!(buf.len(), 20_000);
        assert_eq!(buf[0], 0.0);

        compact_play_buf(&mut buf, origin, 8_000, rate, |o| origin = o);
        assert_eq!(origin, 8_000);
        assert_eq!(buf.len(), 12_000);
        assert_eq!(buf[0], 8_000.0);
        // 通算の位置・届いた長さ
        let pos = 8_000;
        assert_eq!(origin + buf.len(), 20_000);
        assert!(pos >= origin);
        // まだ届いた分が残っている
        assert!(origin + buf.len() > pos);

        // 全部再生したら空になる
        compact_play_buf(&mut buf, origin, 20_000, rate, |o| origin = o);
        assert_eq!(origin, 20_000);
        assert!(buf.is_empty());
        assert!(buf.capacity() <= cap0);
        assert!(buf.capacity() < cap0 || cap0 == 20_000); // shrink when cap is clearly larger
    }

    #[test]
    fn compact_shrinks_excess_capacity() {
        let mut buf = Vec::with_capacity(200_000);
        buf.extend(std::iter::repeat(1.0f32).take(50_000));
        let cap0 = buf.capacity();
        let mut origin = 0usize;
        compact_play_buf(&mut buf, origin, 50_000, 10_000, |o| origin = o);
        assert_eq!(origin, 50_000);
        assert!(buf.is_empty());
        assert!(buf.capacity() < cap0);
        assert!(buf.capacity() <= 20_000, "capacity {}", buf.capacity());
    }
}

#[cfg(test)]
mod buffer_tests {
    use super::*;

    #[test]
    fn fit_clamps_to_limits_and_device_range() {
        // 機器の範囲が分からなければ、受け付ける幅にだけ収める
        assert_eq!(fit_buffer_frames(256, None), 256);
        assert_eq!(fit_buffer_frames(0, None), OUT_BUFFER_MIN);
        assert_eq!(fit_buffer_frames(1, None), 32);
        assert_eq!(fit_buffer_frames(100_000, None), OUT_BUFFER_MAX);
        // 機器の範囲の中ならそのまま、外なら端へ
        assert_eq!(fit_buffer_frames(256, Some((15, 4096))), 256);
        assert_eq!(fit_buffer_frames(64, Some((128, 4096))), 128);
        assert_eq!(fit_buffer_frames(8192, Some((15, 4096))), 4096);
        // 機器の範囲が受け付ける幅より狭い下限（15）でも、32 より下は頼まない
        assert_eq!(fit_buffer_frames(16, Some((15, 4096))), 32);
        // 壊れた範囲（min > max）は使わない
        assert_eq!(fit_buffer_frames(256, Some((4096, 15))), 256);
    }

    #[test]
    fn fixed_falls_back_to_default_once() {
        assert_eq!(
            fallback_buffer(BufferSize::Fixed(256)),
            Some(BufferSize::Default)
        );
        assert_eq!(fallback_buffer(BufferSize::Default), None);
    }

    #[test]
    fn buffer_line_says_asked_and_used() {
        assert_eq!(
            buffer_text(None, false, None, 48_000),
            "出口のバッファ: 頼まない（機器の既定）。まだ鳴らしていない"
        );
        assert_eq!(
            buffer_text(Some(256), false, Some((256, 256)), 48_000),
            "出口のバッファ: 256 フレームを頼んだ。コールバックで受け取ったのは 256〜256 フレーム（5.3〜5.3 ms）"
        );
        let l = buffer_text(Some(64), true, Some((512, 512)), 48_000);
        assert!(
            l.contains("64 フレームを頼んだが作れず機器の既定に戻した"),
            "{l}"
        );
        assert!(l.contains("512〜512 フレーム（10.7〜10.7 ms）"), "{l}");
    }
}
