//! 声の作り手の継ぎ目。`begin` で文を渡し、`poll` で届いた分を受け取る（作りながら鳴らすため）。

use std::time::{Duration, Instant};

use desk_companion_proto::state::Vowel;
use desk_companion_proto::vowel::synth_vowel;

/// 1 回の `poll` で受け取ったもの。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct VoiceChunk {
    pub samples: Vec<i16>,
    /// 標本化周波数（まだ分からなければ 0）。
    pub rate: u32,
    /// もう届かない。
    pub done: bool,
}

pub trait VoiceSource {
    /// 表示用の名前。
    fn name(&self) -> String;
    /// 文を渡して作り始める。前の分は捨てる。
    fn begin(&mut self, text: &str) -> Result<(), String>;
    /// 届いた分を受け取る（無ければ空）。Mac では OS からの知らせを受け取るため、ここで run loop を少し回す。
    fn poll(&mut self) -> VoiceChunk;
    /// r11: 文を区切らずに丸ごと作り始める（母音の合わせ用。区切る包みだけが違う動きをする）。
    fn begin_whole(&mut self, text: &str) -> Result<(), String> {
        self.begin(text)
    }
    /// r11: 今の様子の短い表示（窓の題・記録用。無ければ None）。
    fn status(&self) -> Option<String> {
        None
    }
    /// r11: 直前の失敗を受け取る（受け取ったら消える）。
    fn take_error(&mut self) -> Option<String> {
        None
    }
    /// r18: 次の `begin` が返事の最初の区切りか（最初の声を早くする作り方を選べる作り手だけが使う）。
    fn set_first(&mut self, _first: bool) {}
    /// r18: 手が空いていれば、鳴らさない短い声を 1 つ作って温めておく（話し始めを見つけたとき。声は捨てる）。
    /// r130: 頼めたら true
    fn warm(&mut self) -> bool {
        false
    }
    /// r22: 次に作る区切りの字数（区切る包みだけが知っている。無ければ None）。
    fn next_chars(&self) -> Option<usize> {
        None
    }
    /// r26: `--llm-stream`。最初の区切り `early` だけを `begin` した後、全文 `full` が揃ったら残りを足す。
    /// 全文の最初の区切りが `early` と同じなら true（違えば、作り始めた `early` を最初の区切りとして残りを足し、false）。
    /// 区切る包みだけが対応する（他は何もしないで false）
    fn continue_after(&mut self, _early: &str, _full: &str) -> bool {
        false
    }
    /// r97: 声の様子（caption）を一時的に替える（None で元へ）。替えられる作り手だけが使う
    fn set_style(&mut self, _caption: Option<&str>) {}
    /// r163: 次の `begin` 1 回だけ、文の切れ目のつなぎ（`--tts-join`）で区切り・整える（台本の読み上げ・おやすみモード）。
    /// `false` で取り消す。区切る包みが `--tts-join` で作られたときだけ効く（他は何もしない）
    fn arm_join(&mut self, _on: bool) {}
    /// r101: 前もって作る声の切れ端（夜に `begin` へ渡す文が、声の様子を替えた間にどう区切られるか）
    fn prepare_pieces(&self, text: &str) -> Vec<String> {
        vec![text.to_string()]
    }
    /// r101: 切れ端を 1 つ、前もって作る（`round` 番目の seed。作り手が仲立ちの中に取っておく）。頼めなければ false
    fn prepare(&mut self, _piece: &str, _style: Option<&str>, _round: u32) -> bool {
        false
    }
    /// r101: 前もって作る声の返事を読む。次を頼めるなら true
    fn prepare_idle(&mut self) -> bool {
        false
    }
    /// r166: 夜間の作業のため子を止める（既定は何もしない）。`dead` にはしない。
    fn park(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// r166: 止めていた子を戻す。失敗したら呼び手がまた試す。
    fn resume(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn is_parked(&self) -> bool {
        false
    }
    /// 止めた子のプロセスがいなくなったら true（既定は待つものがない）。
    fn park_settled(&self) -> bool {
        true
    }
}

/// r11: 文を 1 つ丸ごと作らせ、届いた分をメモリの中に集める（`limit_s` 秒で打ち切る）。戻り値は 標本・周波数・かかった ms。
impl VoiceSource for Box<dyn VoiceSource> {
    fn set_style(&mut self, caption: Option<&str>) {
        (**self).set_style(caption)
    }
    fn arm_join(&mut self, on: bool) {
        (**self).arm_join(on)
    }
    fn prepare_pieces(&self, text: &str) -> Vec<String> {
        (**self).prepare_pieces(text)
    }
    fn prepare(&mut self, piece: &str, style: Option<&str>, round: u32) -> bool {
        (**self).prepare(piece, style, round)
    }
    fn prepare_idle(&mut self) -> bool {
        (**self).prepare_idle()
    }
    fn name(&self) -> String {
        (**self).name()
    }
    fn begin(&mut self, text: &str) -> Result<(), String> {
        (**self).begin(text)
    }
    fn poll(&mut self) -> VoiceChunk {
        (**self).poll()
    }
    fn begin_whole(&mut self, text: &str) -> Result<(), String> {
        (**self).begin_whole(text)
    }
    fn continue_after(&mut self, early: &str, full: &str) -> bool {
        (**self).continue_after(early, full)
    }
    fn status(&self) -> Option<String> {
        (**self).status()
    }
    fn take_error(&mut self) -> Option<String> {
        (**self).take_error()
    }
    fn set_first(&mut self, first: bool) {
        (**self).set_first(first)
    }
    fn next_chars(&self) -> Option<usize> {
        (**self).next_chars()
    }
    fn warm(&mut self) -> bool {
        (**self).warm()
    }
    fn park(&mut self) -> Result<(), String> {
        (**self).park()
    }
    fn resume(&mut self) -> Result<(), String> {
        (**self).resume()
    }
    fn is_parked(&self) -> bool {
        (**self).is_parked()
    }
    fn park_settled(&self) -> bool {
        (**self).park_settled()
    }
}

pub fn collect_whole(v: &mut dyn VoiceSource, text: &str, limit_s: u64) -> (Vec<i16>, u32, u128) {
    let t = Instant::now();
    let mut s = Vec::new();
    let mut rate = 0;
    if v.begin_whole(text).is_ok() {
        loop {
            let c = v.poll();
            if c.rate != 0 {
                rate = c.rate;
                s.extend_from_slice(&c.samples);
            }
            if c.done || t.elapsed().as_secs() > limit_s {
                break;
            }
            if c.samples.is_empty() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    (s, rate, t.elapsed().as_millis())
}

/// r111: 声の大きさ。20 ms ごとの窓のうち `LEVEL_FLOOR_DB` を超える窓（声のあるところ）の平均の強さと、いちばん大きい標本（どちらも dBFS）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub active_db: f32,
    pub peak_db: f32,
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:.1} dBFS（山 {:.1}）", self.active_db, self.peak_db)
    }
}

/// r111: 声のあるところとみなす窓の強さの下限
pub const LEVEL_FLOOR_DB: f32 = -45.0;
/// r111: 前もって作る声をそろえる大きさ。r111 ではおやすみモードの作り置きの声（ささやき気味、真ん中 -15.7 dBFS）に合わせて -16 にしたが、
/// 「はい、なあに？」は元が -14.2 で、かえって小さくなった。ふだんの返事は -14.9・-10.7 dBFS だったので、r112 で -13 に上げた
pub const EVEN_TARGET_DB: f32 = -13.0;
/// r111: そろえるときに上げる・下げる幅の上限
pub const EVEN_MAX_UP_DB: f32 = 10.0;
pub const EVEN_MAX_DOWN_DB: f32 = 6.0;
/// r111: 上げたあとに山がここを超えないよう、そこだけ滑らかに抑える（-1 dBFS）
const EVEN_CEIL: f32 = 0.891;

pub fn level(s: &[i16], rate: u32) -> Option<Level> {
    let fr = (rate as usize / 50).max(1);
    let floor = 10f64.powf(LEVEL_FLOOR_DB as f64 / 10.0) * 32768.0 * 32768.0;
    let (mut sum, mut n) = (0f64, 0usize);
    for w in s.chunks_exact(fr) {
        let e = w.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>() / fr as f64;
        if e > floor {
            sum += e;
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    let peak = s
        .iter()
        .map(|&x| (x as i32).unsigned_abs())
        .max()
        .unwrap_or(0) as f64;
    let db = |e: f64| (10.0 * (e / (32768.0 * 32768.0)).log10()) as f32;
    Some(Level {
        active_db: db(sum / n as f64),
        peak_db: db((peak * peak).max(1.0)),
    })
}

/// r111: 声の大きさを `target_db` にそろえる（上げ下げの幅は上限まで。山は -1 dBFS を超えないよう、
/// その手前 3 ms から抑えて 50 ms かけて戻す）。そろえる前と後の大きさを返す。声のあるところがなければ何もしない
pub fn even_out(s: &mut [i16], rate: u32, target_db: f32) -> Option<(Level, Level)> {
    let before = level(s, rate)?;
    let g_db = (target_db - before.active_db).clamp(-EVEN_MAX_DOWN_DB, EVEN_MAX_UP_DB);
    if g_db.abs() < 0.5 {
        return Some((before, before));
    }
    let g = 10f32.powf(g_db / 20.0);
    let ceil = EVEN_CEIL * 32767.0;
    // 抑える量（1 = 抑えない）。山の手前から下げ（後ろから）、山の後はゆっくり戻す（前から）
    let mut e: Vec<f32> = s
        .iter()
        .map(|&x| {
            let y = (x as f32).abs() * g;
            if y > ceil {
                ceil / y
            } else {
                1.0
            }
        })
        .collect();
    let attack = 1.0 / (rate as f32 * 0.003).max(1.0);
    let release = 1.0 / (rate as f32 * 0.050).max(1.0);
    for i in (0..e.len().saturating_sub(1)).rev() {
        e[i] = e[i].min(e[i + 1] + attack);
    }
    for i in 1..e.len() {
        e[i] = e[i].min(e[i - 1] + release);
    }
    for (x, k) in s.iter_mut().zip(&e) {
        *x = (*x as f32 * g * k).round().clamp(-32768.0, 32767.0) as i16;
    }
    let after = level(s, rate)?;
    Some((before, after))
}

/// r72: 決まった文の声を前もって作っておき、その文が `begin` に来たら作り手に頼まずにすぐ返す
/// （呼びかけだけのときの「はい、なあに？」。待っている間が長いと作り手が冷えて 6 秒かかったため）。
/// 声はメモリの中だけ。ほかの文はそのまま中の作り手に渡す
pub struct CachedVoice<V: VoiceSource> {
    inner: V,
    cache: Vec<(String, Vec<i16>, u32)>,
    pending: Option<VoiceChunk>,
    serving: bool,
}

impl<V: VoiceSource> CachedVoice<V> {
    pub fn new(inner: V) -> Self {
        Self {
            inner,
            cache: Vec::new(),
            pending: None,
            serving: false,
        }
    }

    /// `text` の声を中の作り手で丸ごと作り、大きさをそろえて（r111）覚える。
    /// 覚えたら (標本の数, 周波数, かかった ms, そろえる前と後の大きさ)
    #[allow(clippy::type_complexity)]
    pub fn prepare(
        &mut self,
        text: &str,
        limit_s: u64,
    ) -> Result<(usize, u32, u128, Option<(Level, Level)>), String> {
        let (mut s, rate, ms) = collect_whole(&mut self.inner, text, limit_s);
        if s.is_empty() || rate == 0 {
            return Err(format!("声が届かなかった（{ms} ms）"));
        }
        let lv = even_out(&mut s, rate, EVEN_TARGET_DB);
        let n = s.len();
        self.cache.retain(|(t, _, _)| t != text);
        self.cache.push((text.to_string(), s, rate));
        Ok((n, rate, ms, lv))
    }

    /// 覚えた声で返せる文か
    pub fn has(&self, text: &str) -> bool {
        self.cache.iter().any(|(t, _, _)| t == text)
    }
}

impl<V: VoiceSource> Drop for CachedVoice<V> {
    fn drop(&mut self) {
        for (_, s, _) in self.cache.iter_mut() {
            s.fill(0);
        }
    }
}

impl<V: VoiceSource> VoiceSource for CachedVoice<V> {
    fn set_style(&mut self, caption: Option<&str>) {
        self.inner.set_style(caption)
    }
    fn arm_join(&mut self, on: bool) {
        self.inner.arm_join(on)
    }
    fn prepare_pieces(&self, text: &str) -> Vec<String> {
        self.inner.prepare_pieces(text)
    }
    fn prepare(&mut self, piece: &str, style: Option<&str>, round: u32) -> bool {
        self.inner.prepare(piece, style, round)
    }
    fn prepare_idle(&mut self) -> bool {
        self.inner.prepare_idle()
    }
    fn name(&self) -> String {
        self.inner.name()
    }
    fn begin(&mut self, text: &str) -> Result<(), String> {
        if let Some((_, s, rate)) = self.cache.iter().find(|(t, _, _)| t == text) {
            // r163: 中の作り手に頼まないので、次の頼みに残さない
            self.inner.arm_join(false);
            self.pending = Some(VoiceChunk {
                samples: s.clone(),
                rate: *rate,
                done: true,
            });
            self.serving = true;
            return Ok(());
        }
        self.pending = None;
        self.serving = false;
        self.inner.begin(text)
    }
    fn poll(&mut self) -> VoiceChunk {
        if self.serving {
            return self.pending.take().unwrap_or(VoiceChunk {
                done: true,
                ..Default::default()
            });
        }
        self.inner.poll()
    }
    fn begin_whole(&mut self, text: &str) -> Result<(), String> {
        self.pending = None;
        self.serving = false;
        self.inner.begin_whole(text)
    }
    fn continue_after(&mut self, early: &str, full: &str) -> bool {
        !self.serving && self.inner.continue_after(early, full)
    }
    fn status(&self) -> Option<String> {
        self.inner.status()
    }
    fn take_error(&mut self) -> Option<String> {
        self.inner.take_error()
    }
    fn set_first(&mut self, first: bool) {
        self.inner.set_first(first)
    }
    fn next_chars(&self) -> Option<usize> {
        if self.serving {
            None
        } else {
            self.inner.next_chars()
        }
    }
    fn warm(&mut self) -> bool {
        self.inner.warm()
    }
    fn park(&mut self) -> Result<(), String> {
        self.inner.park()
    }
    fn resume(&mut self) -> Result<(), String> {
        self.inner.resume()
    }
    fn is_parked(&self) -> bool {
        self.inner.is_parked()
    }
    fn park_settled(&self) -> bool {
        self.inner.park_settled()
    }
}

/// 箱の確かめ用の偽物: 文の長さに応じた母音の並びを、決めた遅れの後に、決めた間隔で少しずつ渡す。
pub struct FakeVoice {
    pub rate: u32,
    pub first_delay: Duration,
    pub chunk_every: Duration,
    pub chunk_ms: u64,
    pending: Vec<i16>,
    started: Option<Instant>,
    sent_chunks: u64,
}

impl FakeVoice {
    pub fn new(first_delay_ms: u64, chunk_every_ms: u64, chunk_ms: u64) -> Self {
        Self {
            rate: 16_000,
            first_delay: Duration::from_millis(first_delay_ms),
            chunk_every: Duration::from_millis(chunk_every_ms),
            chunk_ms,
            pending: Vec::new(),
            started: None,
            sent_chunks: 0,
        }
    }

    /// 文から作る音（1 文字ごとに 1 母音 120 ms ＋ 30 ms の無音。最大 30 文字）。
    pub fn render(text: &str, rate: u32) -> Vec<i16> {
        let vs = [Vowel::A, Vowel::I, Vowel::U, Vowel::E, Vowel::O];
        let mut v = Vec::new();
        for (i, _) in text.chars().take(30).enumerate() {
            v.extend(synth_vowel(vs[i % 5], 140.0, rate, 120));
            v.extend(std::iter::repeat_n(0i16, (rate as usize) * 30 / 1000));
        }
        v
    }
}

impl VoiceSource for FakeVoice {
    fn name(&self) -> String {
        format!(
            "偽物の声（母音の合成。最初まで {} ms・{} ms ごとに {} ms ずつ）",
            self.first_delay.as_millis(),
            self.chunk_every.as_millis(),
            self.chunk_ms
        )
    }

    fn begin(&mut self, text: &str) -> Result<(), String> {
        self.pending = Self::render(text, self.rate);
        self.started = Some(Instant::now());
        self.sent_chunks = 0;
        Ok(())
    }

    fn poll(&mut self) -> VoiceChunk {
        let Some(t0) = self.started else {
            return VoiceChunk::default();
        };
        let el = t0.elapsed();
        if el < self.first_delay {
            return VoiceChunk {
                rate: self.rate,
                ..VoiceChunk::default()
            };
        }
        let due =
            1 + ((el - self.first_delay).as_millis() / self.chunk_every.as_millis().max(1)) as u64;
        let per = (self.rate as u64 * self.chunk_ms / 1000) as usize;
        let mut out = Vec::new();
        while self.sent_chunks < due && !self.pending.is_empty() {
            let n = per.min(self.pending.len());
            out.extend(self.pending.drain(..n));
            self.sent_chunks += 1;
        }
        let done = self.pending.is_empty();
        if done {
            self.started = None;
        }
        VoiceChunk {
            samples: out,
            rate: self.rate,
            done,
        }
    }
}

/// 文を「。」「！」「？」「、」の後ろで区切り、前から 1 つずつ中の作り手に渡す（r5）。
/// 最初の声が届くまでの時間は文が短いほど短い見込みのため、最初の区切りだけを先に作る。
/// `min_chars` より短い区切りは次とつなげる。
pub struct SentenceSplit<V: VoiceSource> {
    inner: V,
    rest: std::collections::VecDeque<String>,
    /// r22: いま作っている（2 つ目からの）区切りの字数
    making: Option<usize>,
    pub min_chars: usize,
    /// r24: 最初の区切りだけの最小の字数（None なら `min_chars` と同じ）
    pub first_min_chars: Option<usize>,
    pub split_comma: bool,
    /// r101: 声の様子を替えている間（おやすみモード）。読点では区切らない（読点で終わる区切りは、ささやく声で
    /// 終わりに余計な音が入って切れやすい。`docs/records/history.md` §107）
    styled: bool,
    /// r163: `--tts-join` で作った（既定オフ）。オフなら `arm_join` は何もしない
    pub join: bool,
    /// r163: 次の `begin` をつなぎで区切る（`arm_join`）
    armed: bool,
    /// r163: 今の文をつなぎで区切っている（区切りは `tts_join::split_pieces`、届いた切れ端は `tts_join::shape`）
    joining: bool,
    /// r163: 今の切れ端で届いた声の数（1 回で丸ごと届いた切れ端だけ整える）
    piece_chunks: usize,
}

impl<V: VoiceSource> SentenceSplit<V> {
    pub fn new(inner: V, min_chars: usize, split_comma: bool) -> Self {
        Self {
            inner,
            rest: Default::default(),
            making: None,
            min_chars,
            first_min_chars: None,
            split_comma,
            styled: false,
            join: false,
            armed: false,
            joining: false,
            piece_chunks: 0,
        }
    }

    /// r163: 今の文の区切り（つなぎのときは `tts_join::split_pieces`）
    fn pieces(&self, text: &str) -> Vec<String> {
        if self.joining {
            return crate::tts_join::split_pieces(text, crate::tts_join::MIN_CHARS);
        }
        let first = self.first_min_chars.unwrap_or(self.min_chars).max(1);
        Self::split_first(text, first, self.min_chars, self.comma())
    }

    pub fn inner(&self) -> &V {
        &self.inner
    }

    /// 今、読点でも区切るか（r101: 声の様子を替えている間は区切らない）
    fn comma(&self) -> bool {
        self.split_comma && !self.styled
    }

    /// 区切った並び。
    pub fn split(text: &str, min_chars: usize, split_comma: bool) -> Vec<String> {
        Self::split_first(text, min_chars, min_chars, split_comma)
    }

    /// r24: 最初の区切りだけ `first_min` 字で区切る（2 つ目からは `min_chars`）。
    pub fn split_first(
        text: &str,
        first_min: usize,
        min_chars: usize,
        split_comma: bool,
    ) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut cur = String::new();
        for ch in text.chars() {
            cur.push(ch);
            let end = matches!(ch, '。' | '！' | '？' | '!' | '?')
                || (split_comma && matches!(ch, '、' | ','));
            let need = if out.is_empty() { first_min } else { min_chars };
            if end && cur.chars().count() >= need {
                out.push(std::mem::take(&mut cur));
            }
        }
        if !cur.trim().is_empty() {
            match out.last_mut() {
                Some(last) if cur.chars().count() < min_chars => last.push_str(&cur),
                _ => out.push(cur),
            }
        }
        out
    }
}

impl<V: VoiceSource> VoiceSource for SentenceSplit<V> {
    fn set_style(&mut self, caption: Option<&str>) {
        self.styled = caption.is_some();
        self.inner.set_style(caption)
    }
    fn arm_join(&mut self, on: bool) {
        self.armed = on && self.join;
    }
    /// 声の様子を替えた間（おやすみモード）と同じ区切り（読点では区切らない）。r163: `--tts-join` ならつなぎの区切り
    fn prepare_pieces(&self, text: &str) -> Vec<String> {
        if self.join {
            return crate::tts_join::split_pieces(text, crate::tts_join::MIN_CHARS);
        }
        let first = self.first_min_chars.unwrap_or(self.min_chars).max(1);
        Self::split_first(text, first, self.min_chars, false)
    }
    fn prepare(&mut self, piece: &str, style: Option<&str>, round: u32) -> bool {
        self.inner.prepare(piece, style, round)
    }
    fn prepare_idle(&mut self) -> bool {
        self.inner.prepare_idle()
    }
    fn name(&self) -> String {
        format!(
            "{}（文を区切って前から作る。{} 文字以上で区切る{}）",
            self.inner.name(),
            self.min_chars,
            if self.split_comma {
                "、読点でも区切る"
            } else {
                ""
            }
        )
    }

    fn begin_whole(&mut self, text: &str) -> Result<(), String> {
        self.rest.clear();
        self.armed = false;
        self.joining = false;
        self.inner.begin_whole(text)
    }

    fn status(&self) -> Option<String> {
        self.inner.status()
    }

    fn take_error(&mut self) -> Option<String> {
        self.inner.take_error()
    }

    fn begin(&mut self, text: &str) -> Result<(), String> {
        self.joining = std::mem::take(&mut self.armed);
        self.piece_chunks = 0;
        self.rest = self.pieces(text).into();
        self.making = None;
        self.inner.set_first(true);
        let r = match self.rest.pop_front() {
            Some(first) => self.inner.begin(&first),
            None => self.inner.begin(text),
        };
        self.inner.set_first(false);
        r
    }

    fn warm(&mut self) -> bool {
        self.inner.warm()
    }

    fn park(&mut self) -> Result<(), String> {
        self.inner.park()
    }

    fn resume(&mut self) -> Result<(), String> {
        self.inner.resume()
    }

    fn is_parked(&self) -> bool {
        self.inner.is_parked()
    }

    fn park_settled(&self) -> bool {
        self.inner.park_settled()
    }

    /// 最初の区切りが届いたときには、次の区切りはもう作り始めている（`poll` で渡す）ので、その字数を返す
    fn next_chars(&self) -> Option<usize> {
        self.making
    }

    fn continue_after(&mut self, early: &str, full: &str) -> bool {
        let mut pieces = self.pieces(full);
        let same = pieces.first().is_some_and(|p| p == early);
        if !pieces.is_empty() {
            pieces.remove(0);
        }
        self.rest.extend(pieces);
        same
    }

    fn poll(&mut self) -> VoiceChunk {
        let mut c = self.inner.poll();
        if self.joining && !c.samples.is_empty() {
            // r163: 1 回で丸ごと届いた切れ端だけ、頭と終わりの無音をそろえてなめらかにする（少しずつ届く声は触らない）
            if c.done && self.piece_chunks == 0 {
                crate::tts_join::shape(&mut c.samples, c.rate);
            }
            self.piece_chunks += 1;
        }
        if c.done {
            self.piece_chunks = 0;
            self.making = None;
            if let Some(next) = self.rest.pop_front() {
                if self.inner.begin(&next).is_ok() {
                    self.making = Some(next.chars().count());
                    c.done = false;
                }
            }
        }
        c
    }
}

/// r116（r41-6 の残り）: 外のイベントの一言（朝の一言・おかえりなど）の区切りを、全部作り終えるまで集めてから
/// 1 つの声として渡す。`SentenceSplit` は 1 つ目の区切りを鳴らす間に 2 つ目を作るので、2 つ目を作るのが 1 つ目の
/// 声より遅いと、文と文の間に隙間ができて別々の 2 文に聞こえる（しばらく話さなかった後の作り手は遅い。
/// `docs/records/history.md` §121・§136）。待っても誰も困らない知らせだけに使う（話しかけへの返事には使わない）。
/// 最初の区切りが届いてから `max_ms` たっても作り終えなければ、集めた分を渡し、後は届いたまま渡す（今までと同じ）。
#[derive(Debug, Clone, Default)]
pub struct Gather {
    buf: Vec<i16>,
    rate: u32,
    first_at: Option<u64>,
    max_ms: u64,
    /// 集めた区切りの数
    pub pieces: u32,
    /// 渡した（もう集めない）。`Some(true)` は作り終えて渡した、`Some(false)` は時間が来て渡した
    pub released: Option<bool>,
}

impl Gather {
    pub fn new(max_ms: u64) -> Self {
        Self {
            max_ms,
            ..Self::default()
        }
    }

    /// 作り手から届いた 1 回分を受け、いま出口へ渡す分を返す（集めている間は空で `done` も false）
    pub fn push(&mut self, ch: VoiceChunk, now: u64) -> VoiceChunk {
        if self.released.is_some() {
            return ch;
        }
        if !ch.samples.is_empty() {
            self.first_at.get_or_insert(now);
            self.pieces += 1;
            if self.rate == 0 {
                self.rate = ch.rate;
            }
            self.buf.extend_from_slice(&ch.samples);
        }
        let late = self
            .first_at
            .is_some_and(|t| now >= t.saturating_add(self.max_ms));
        if ch.done || late {
            self.released = Some(ch.done);
            return VoiceChunk {
                samples: std::mem::take(&mut self.buf),
                rate: if self.rate == 0 { ch.rate } else { self.rate },
                done: ch.done,
            };
        }
        VoiceChunk {
            rate: ch.rate,
            ..VoiceChunk::default()
        }
    }

    /// 最初の区切りが届いてから渡すまでの ms（まだなら None）
    pub fn waited_ms(&self, now: u64) -> Option<u64> {
        self.first_at.map(|t| now.saturating_sub(t))
    }
}

/// r116: 知らせの一言の区切りを集めて待つ上限（ms）。最初の区切りが届いてからの時間。
/// しばらく話さなかった後の作り手は 1 文に 20 秒かかったことがある（`docs/records/history.md` §121）ので、それより長め
pub const EXT_GATHER_MAX_MS: u64 = 25_000;

pub use crate::irodori::{json_escape, IrodoriOptions, IrodoriVoice};

/// r11: 1 つ目の声の作り手（Irodori）が作れなかった文を、2 つ目（Mac の OS の声・箱では偽の声）で作り直す。
/// 2 つ目の声は `out_rate` に線形補間で揃える（1 つの流れの中で周波数が変わらないように）。声はメモリの中だけ。
pub struct Fallback {
    primary: Box<dyn VoiceSource>,
    backup: Box<dyn VoiceSource>,
    out_rate: u32,
    text: String,
    whole: bool,
    got_any: bool,
    using_backup: bool,
    pub fallbacks: u64,
    last_error: Option<String>,
}

impl Fallback {
    pub fn new(primary: Box<dyn VoiceSource>, backup: Box<dyn VoiceSource>, out_rate: u32) -> Self {
        Self {
            primary,
            backup,
            out_rate,
            text: String::new(),
            whole: false,
            got_any: false,
            using_backup: false,
            fallbacks: 0,
            last_error: None,
        }
    }

    fn switch(&mut self, why: String) -> Result<(), String> {
        self.fallbacks += 1;
        self.using_backup = true;
        self.last_error = Some(format!("{why}。代わりの声（{}）で作る", self.backup.name()));
        let t = self.text.clone();
        if self.whole {
            self.backup.begin_whole(&t)
        } else {
            self.backup.begin(&t)
        }
    }

    fn start(&mut self, text: &str, whole: bool) -> Result<(), String> {
        self.text = text.to_string();
        self.whole = whole;
        self.got_any = false;
        self.using_backup = false;
        let r = if whole {
            self.primary.begin_whole(text)
        } else {
            self.primary.begin(text)
        };
        match r {
            Ok(()) => Ok(()),
            Err(e) => self.switch(format!("1 つ目の声が受けない（{e}）")),
        }
    }
}

/// 線形補間で周波数を変える（代わりの声を揃える用）。
pub fn resample_linear(x: &[i16], from: u32, to: u32) -> Vec<i16> {
    if from == to || x.is_empty() || from == 0 || to == 0 {
        return x.to_vec();
    }
    let n = ((x.len() as u64 * to as u64) / from as u64).max(1) as usize;
    let step = from as f64 / to as f64;
    (0..n)
        .map(|i| {
            let p = i as f64 * step;
            let j = p.floor() as usize;
            let f = p - j as f64;
            let a = x[j.min(x.len() - 1)] as f64;
            let b = x[(j + 1).min(x.len() - 1)] as f64;
            (a + (b - a) * f).round().clamp(-32768.0, 32767.0) as i16
        })
        .collect()
}

impl VoiceSource for Fallback {
    fn set_style(&mut self, caption: Option<&str>) {
        self.primary.set_style(caption)
    }
    fn arm_join(&mut self, on: bool) {
        self.primary.arm_join(on)
    }
    fn prepare_pieces(&self, text: &str) -> Vec<String> {
        self.primary.prepare_pieces(text)
    }
    fn prepare(&mut self, piece: &str, style: Option<&str>, round: u32) -> bool {
        self.primary.prepare(piece, style, round)
    }
    fn prepare_idle(&mut self) -> bool {
        self.primary.prepare_idle()
    }
    fn name(&self) -> String {
        format!(
            "{}（作れないときは {}）",
            self.primary.name(),
            self.backup.name()
        )
    }

    fn begin(&mut self, text: &str) -> Result<(), String> {
        self.start(text, false)
    }

    fn begin_whole(&mut self, text: &str) -> Result<(), String> {
        self.start(text, true)
    }

    fn continue_after(&mut self, early: &str, full: &str) -> bool {
        !self.using_backup && self.primary.continue_after(early, full)
    }

    fn poll(&mut self) -> VoiceChunk {
        if self.using_backup {
            let mut c = self.backup.poll();
            if c.rate != 0 && c.rate != self.out_rate {
                let r = resample_linear(&c.samples, c.rate, self.out_rate);
                c.samples.iter_mut().for_each(|x| *x = 0);
                c.samples = r;
                c.rate = self.out_rate;
            }
            return c;
        }
        let c = self.primary.poll();
        if !c.samples.is_empty() {
            self.got_any = true;
        }
        if c.done && !self.got_any {
            let why = self
                .primary
                .take_error()
                .unwrap_or_else(|| "1 つ目の声が空で終わった".into());
            if self.switch(why).is_err() {
                return c;
            }
            return VoiceChunk::default();
        }
        c
    }

    fn status(&self) -> Option<String> {
        let p = self.primary.status().unwrap_or_default();
        Some(if self.fallbacks > 0 {
            format!("{p}・代わりの声 {} 回", self.fallbacks)
        } else {
            p
        })
    }

    fn take_error(&mut self) -> Option<String> {
        self.last_error.take().or_else(|| self.primary.take_error())
    }

    fn set_first(&mut self, first: bool) {
        self.primary.set_first(first)
    }

    fn next_chars(&self) -> Option<usize> {
        self.primary.next_chars()
    }

    fn warm(&mut self) -> bool {
        !self.using_backup && self.primary.warm()
    }

    // 主の声（Irodori）だけを止め・戻す。代わりの声（OS の声など）は触らない（止めた間の代替も保てる）
    fn park(&mut self) -> Result<(), String> {
        self.primary.park()
    }

    fn resume(&mut self) -> Result<(), String> {
        self.primary.resume()
    }

    fn is_parked(&self) -> bool {
        self.primary.is_parked()
    }

    fn park_settled(&self) -> bool {
        self.primary.park_settled()
    }
}

/// Mac の OS の声（AVSpeechSynthesizer の writeUtterance:toBufferCallback:）。届いた分をその都度渡す。メモリの中だけ。
#[cfg(target_os = "macos")]
pub struct OsVoice {
    voice_id: Option<String>,
    synth: Option<crate::tts::Synthesis>,
    pub buffers_seen: usize,
}

#[cfg(target_os = "macos")]
impl OsVoice {
    pub fn new(voice_id: Option<String>) -> Self {
        Self {
            voice_id,
            synth: None,
            buffers_seen: 0,
        }
    }
}

#[cfg(target_os = "macos")]
impl VoiceSource for OsVoice {
    fn name(&self) -> String {
        match crate::tts::voice_for_language("ja-JP") {
            Some(v) if self.voice_id.is_none() => format!("OS の声 {} / {}", v.name, v.identifier),
            _ => format!("OS の声 {:?}", self.voice_id),
        }
    }

    fn begin(&mut self, text: &str) -> Result<(), String> {
        self.synth = Some(crate::tts::synthesize(text, self.voice_id.as_deref())?);
        self.buffers_seen = 0;
        Ok(())
    }

    fn poll(&mut self) -> VoiceChunk {
        crate::tts::pump(1);
        let Some(s) = self.synth.as_ref() else {
            return VoiceChunk::default();
        };
        let mut st = s.state.lock().unwrap();
        self.buffers_seen = st.buffers;
        let out = VoiceChunk {
            samples: std::mem::take(&mut st.samples),
            rate: st.sample_rate,
            done: st.done,
        };
        drop(st);
        if out.done {
            self.synth = None;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_takes_over_an_empty_result() {
        struct Empty;
        impl VoiceSource for Empty {
            fn name(&self) -> String {
                "空".into()
            }
            fn begin(&mut self, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn poll(&mut self) -> VoiceChunk {
                VoiceChunk {
                    done: true,
                    ..VoiceChunk::default()
                }
            }
            fn take_error(&mut self) -> Option<String> {
                Some("作れなかった".into())
            }
        }
        let mut f = Fallback::new(
            Box::new(Empty),
            Box::new(FakeVoice::new(10, 5, 100)),
            48_000,
        );
        f.begin("はい。").unwrap();
        let mut n = 0;
        let mut rates = std::collections::BTreeSet::new();
        for _ in 0..10_000 {
            let c = f.poll();
            if c.rate != 0 {
                rates.insert(c.rate);
            }
            n += c.samples.len();
            if c.done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(rates.into_iter().collect::<Vec<_>>(), vec![48_000]);
        assert!((21_000..=21_700).contains(&n), "{n}");
        assert_eq!(f.fallbacks, 1);
        assert!(f.take_error().unwrap().contains("代わりの声"));
        assert_eq!(resample_linear(&[0, 100], 1, 2), vec![0, 50, 100, 100]);
    }

    #[test]
    fn split_sentences() {
        type S = SentenceSplit<FakeVoice>;
        assert_eq!(
            S::split("はい、聞こえました。今はお試しの返事です。", 4, false),
            vec!["はい、聞こえました。", "今はお試しの返事です。"]
        );
        assert_eq!(
            S::split("はい、聞こえました。今は", 4, true),
            vec!["はい、聞こえました。今は"]
        );
        assert_eq!(
            S::split("こんにちは、今日も、よろしく。", 4, true),
            vec!["こんにちは、", "今日も、", "よろしく。"]
        );
        assert_eq!(
            S::split("あ。いいいいい。", 3, false),
            vec!["あ。いいいいい。"]
        );
        assert_eq!(S::split("ねえ", 4, false), vec!["ねえ"]);
    }

    #[test]
    fn split_voice_gives_all_parts_once() {
        let mut v = SentenceSplit::new(FakeVoice::new(0, 1, 50), 2, false);
        v.begin("あい。うえお。").unwrap();
        let total =
            FakeVoice::render("あい。", 16_000).len() + FakeVoice::render("うえお。", 16_000).len();
        let mut got = 0;
        for _ in 0..20_000 {
            let c = v.poll();
            got += c.samples.len();
            if c.done {
                break;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        assert_eq!(got, total);
    }

    #[test]
    fn split_voice_tells_the_chars_of_the_part_being_made() {
        let mut v = SentenceSplit::new(FakeVoice::new(0, 1, 50), 2, false);
        v.begin("あい。うえお。").unwrap();
        assert_eq!(v.next_chars(), None);
        let mut seen = Vec::new();
        for _ in 0..20_000 {
            let c = v.poll();
            if seen.last() != Some(&v.next_chars()) {
                seen.push(v.next_chars());
            }
            if c.done {
                break;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        assert_eq!(seen, vec![None, Some(4), None]);
    }

    #[test]
    fn fake_voice_arrives_in_pieces_and_ends() {
        let mut v = FakeVoice::new(0, 1, 50);
        v.begin("あいう").unwrap();
        let total = FakeVoice::render("あいう", 16_000).len();
        let mut got = 0;
        let mut pieces = 0;
        for _ in 0..10_000 {
            let c = v.poll();
            if !c.samples.is_empty() {
                pieces += 1;
                got += c.samples.len();
            }
            if c.done {
                break;
            }
            std::thread::sleep(Duration::from_micros(300));
        }
        assert_eq!(got, total);
        assert!(pieces > 1);
        assert_eq!(v.poll(), VoiceChunk::default());
    }
}

#[cfg(test)]
mod first_min_tests {
    use super::*;
    #[test]
    fn first_chunk_can_use_its_own_min() {
        let t = "うん、いいね。ケーキにしよう。";
        type S = SentenceSplit<FakeVoice>;
        assert_eq!(S::split(t, 8, true), vec![t]);
        assert_eq!(
            S::split_first(t, 2, 8, true),
            vec!["うん、", "いいね。ケーキにしよう。"]
        );
        assert_eq!(S::split_first(t, 8, 8, true), S::split(t, 8, true));
    }

    #[test]
    fn continue_after_adds_the_rest_and_says_if_the_first_matched() {
        let mut v = SentenceSplit::new(FakeVoice::new(0, 1, 50), 8, true);
        let full = "いいね、一緒に歩こう！お茶も飲もうね。";
        v.begin("いいね、一緒に歩こう！").unwrap();
        assert!(v.continue_after("いいね、一緒に歩こう！", full));
        assert_eq!(v.rest, vec!["お茶も飲もうね。".to_string()]);
        let mut v = SentenceSplit::new(FakeVoice::new(0, 1, 50), 8, true);
        v.begin("ちがう始まりだよ。").unwrap();
        assert!(!v.continue_after("ちがう始まりだよ。", full));
        assert_eq!(v.rest.len(), 1);
    }

    #[test]
    fn prepare_pieces_match_the_styled_split() {
        // r101: 前もって作る切れ端は、夜（声の様子を替えた間）に begin が作る切れ端と同じ
        let t = "👂🐢その音を聞いていると、おじいさんのまぶたも、だんだん重くなってきました。ミルクは眠そう。";
        let mut v = SentenceSplit::new(FakeVoice::new(0, 1, 50), 8, true);
        let pieces = v.prepare_pieces(t);
        v.set_style(Some("ささやく声"));
        v.begin(t).unwrap();
        let mut night = vec![pieces[0].clone()];
        night.extend(v.rest.iter().cloned());
        assert_eq!(pieces, night);
        assert_eq!(pieces.len(), 2);
    }

    #[test]
    fn styled_voice_splits_only_at_sentence_ends() {
        // r101: おやすみモード（声の様子を替えている間）は読点で区切らず、戻したら区切る
        let t = "その音を聞いていると、おじいさんのまぶたも、だんだん重くなってきました。ミルクは眠そう。";
        let mut v = SentenceSplit::new(FakeVoice::new(0, 1, 50), 8, true);
        v.begin(t).unwrap();
        assert_eq!(v.rest.len(), 3);
        v.set_style(Some("ささやく声"));
        v.begin(t).unwrap();
        assert_eq!(v.rest, vec!["ミルクは眠そう。".to_string()]);
        v.set_style(None);
        v.begin(t).unwrap();
        assert_eq!(v.rest.len(), 3);
    }

    /// r163: 1 つの切れ端を 1 回で丸ごと返す偽物（Irodori と同じ）。頭 300 ms・終わり 800 ms の無音
    struct Whole(Option<String>, Vec<String>);
    impl VoiceSource for Whole {
        fn name(&self) -> String {
            "whole".into()
        }
        fn begin(&mut self, t: &str) -> Result<(), String> {
            self.1.push(t.to_string());
            self.0 = Some(t.to_string());
            Ok(())
        }
        fn poll(&mut self) -> VoiceChunk {
            if self.0.take().is_none() {
                return VoiceChunk::default();
            }
            let r = 48_000usize;
            let mut s = vec![0i16; r * 3 / 10];
            s.extend((0..r / 2).map(|i| ((i as f64 * 0.03).sin() * 10_000.0) as i16));
            s.extend(vec![0i16; r * 8 / 10]);
            VoiceChunk {
                samples: s,
                rate: 48_000,
                done: true,
            }
        }
    }

    fn run_all(v: &mut SentenceSplit<Whole>, t: &str) -> Vec<Vec<i16>> {
        v.begin(t).unwrap();
        let mut out = Vec::new();
        for _ in 0..100 {
            let c = v.poll();
            if !c.samples.is_empty() {
                out.push(c.samples);
            }
            if c.done {
                break;
            }
        }
        out
    }

    #[test]
    fn tts_join_is_off_unless_built_with_it_and_armed() {
        let t = "「今日は、風がやさしいな。」ミトは返事のかわりに、のどを鳴らしました。";
        // 既定（--tts-join なし）: arm_join しても今までと同じ（読点で切る・整えない）
        let mut v = SentenceSplit::new(Whole(None, vec![]), 8, true);
        v.arm_join(true);
        let a = run_all(&mut v, t);
        assert_eq!(
            v.inner().1,
            vec![
                "「今日は、風がやさしいな。",
                "」ミトは返事のかわりに、",
                "のどを鳴らしました。"
            ]
        );
        assert!(a.iter().all(|s| s.len() == 48_000 * 16 / 10), "整えない");
        // --tts-join で作っても、arm しない頼み（ふつうの返事）は今までと同じ
        let mut v = SentenceSplit::new(Whole(None, vec![]), 8, true);
        v.join = true;
        let b = run_all(&mut v, t);
        assert_eq!(v.inner().1.len(), 3);
        assert_eq!(a, b);
    }

    #[test]
    fn tts_join_splits_by_sentence_and_shapes_each_piece_once() {
        let t = "「今日は、風がやさしいな。」ミトは返事のかわりに、のどを鳴らしました。";
        let mut v = SentenceSplit::new(Whole(None, vec![]), 8, true);
        v.join = true;
        v.arm_join(true);
        let a = run_all(&mut v, t);
        assert_eq!(
            v.inner().1,
            vec![
                "「今日は、風がやさしいな。」",
                "ミトは返事のかわりに、のどを鳴らしました。"
            ]
        );
        assert_eq!(a.len(), 2);
        for s in &a {
            let (h, tl) = crate::tts_join::silent_ends(s, 48_000);
            assert!(
                h <= 48 * (crate::tts_join::HEAD_KEEP_MS as usize + 10),
                "{h}"
            );
            assert!(
                tl <= 48 * (crate::tts_join::TAIL_KEEP_MS as usize + 10),
                "{tl}"
            );
            assert_eq!((s[0], *s.last().unwrap()), (0, 0));
        }
        // 1 回だけ: 次の頼みは今までどおり
        let n = v.inner().1.len();
        run_all(&mut v, t);
        assert_eq!(v.inner().1.len() - n, 3);
        // 取り消し
        v.arm_join(true);
        v.arm_join(false);
        let n = v.inner().1.len();
        run_all(&mut v, t);
        assert_eq!(v.inner().1.len() - n, 3);
        // 前もって作る切れ端は、つなぎの区切りと同じ
        assert_eq!(
            v.prepare_pieces(t),
            crate::tts_join::split_pieces(t, crate::tts_join::MIN_CHARS)
        );
    }
}

#[cfg(test)]
mod cached_tests {
    use super::*;

    /// 作り手に何回頼んだかを数える偽物
    struct Count(FakeVoice, std::rc::Rc<std::cell::Cell<usize>>);
    impl VoiceSource for Count {
        fn name(&self) -> String {
            self.0.name()
        }
        fn begin(&mut self, t: &str) -> Result<(), String> {
            self.1.set(self.1.get() + 1);
            self.0.begin(t)
        }
        fn poll(&mut self) -> VoiceChunk {
            self.0.poll()
        }
    }

    fn drain(v: &mut dyn VoiceSource) -> (usize, usize) {
        let (mut n, mut polls) = (0, 0);
        for _ in 0..100_000 {
            let c = v.poll();
            polls += 1;
            n += c.samples.len();
            if c.done {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        (n, polls)
    }

    fn tone(rate: u32, ms: u32, amp: f32) -> Vec<i16> {
        (0..rate * ms / 1000)
            .map(|i| {
                (amp * 32767.0 * (i as f32 * 220.0 * std::f32::consts::TAU / rate as f32).sin())
                    as i16
            })
            .collect()
    }

    #[test]
    fn r111_level_counts_only_the_voiced_part() {
        let rate = 48000;
        let mut s = tone(rate, 500, 0.1);
        let a = level(&s, rate).unwrap();
        // 正弦波の強さは振幅 -3 dB
        assert!((a.active_db - (-23.0)).abs() < 0.2, "{a:?}");
        assert!((a.peak_db - (-20.0)).abs() < 0.2, "{a:?}");
        s.extend(vec![0i16; rate as usize]);
        let b = level(&s, rate).unwrap();
        assert!((a.active_db - b.active_db).abs() < 0.01, "無音は数えない");
        assert_eq!(level(&vec![0i16; 4800], rate), None);
        assert_eq!(
            level(&tone(rate, 500, 0.001), rate),
            None,
            "-60 dB は声とみなさない"
        );
    }

    #[test]
    fn r111_even_out_brings_quiet_and_loud_voices_to_the_target_without_clipping() {
        // 決まった目標で確かめる（EVEN_TARGET_DB を変えても同じ）
        const T: f32 = -16.0;
        let rate = 48000;
        // 小さい声（-23）は -16 へ
        let mut q = tone(rate, 500, 0.1);
        let (b, a) = even_out(&mut q, rate, T).unwrap();
        assert!(b.active_db < -22.0);
        assert!((a.active_db - T).abs() < 0.3, "{a:?}");
        // 大きい声（-13.5）は -16 へ（下げるのは 6 dB まで）
        let mut l = tone(rate, 500, 0.3);
        let (_, a) = even_out(&mut l, rate, T).unwrap();
        assert!((a.active_db - T).abs() < 0.3, "{a:?}");
        // 小さい声に強い山があっても、上げた山は -1 dBFS で止まる
        let mut p = tone(rate, 500, 0.1);
        p.extend(tone(rate, 20, 0.5));
        p.extend(tone(rate, 500, 0.1));
        let (b, a) = even_out(&mut p, rate, T).unwrap();
        assert!(b.peak_db < -5.0 && a.peak_db <= -0.9, "{b:?} {a:?}");
        assert!((a.active_db - T).abs() < 1.0, "{a:?}");
        // とても小さい声は上限（+10 dB）まで
        let mut t = tone(rate, 500, 0.01);
        let (b, a) = even_out(&mut t, rate, T).unwrap();
        assert!(
            (a.active_db - b.active_db - EVEN_MAX_UP_DB).abs() < 0.2,
            "{b:?} {a:?}"
        );
        // 近いときは触らない
        let mut n = tone(rate, 500, 0.22);
        let orig = n.clone();
        even_out(&mut n, rate, T).unwrap();
        assert_eq!(n, orig);
    }

    #[test]
    fn r72_prepared_text_is_served_without_asking_the_maker() {
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut v = CachedVoice::new(Count(FakeVoice::new(0, 1, 50), calls.clone()));
        let (n, rate, _, _) = v.prepare("はい、なあに？", 10).unwrap();
        assert!(n > 0 && rate > 0);
        assert!(v.has("はい、なあに？") && !v.has("ほかの文"));
        let before = calls.get();
        v.begin("はい、なあに？").unwrap();
        assert_eq!(v.next_chars(), None);
        let (got, polls) = drain(&mut v);
        assert_eq!((got, polls), (n, 1), "1 回の poll で全部・終わり");
        assert_eq!(calls.get(), before, "作り手には頼まない");
        // ほかの文は作り手へ
        v.begin("こんにちは。").unwrap();
        assert_eq!(calls.get(), before + 1);
        let (got2, _) = drain(&mut v);
        assert!(got2 > 0);
        // もう一度覚えた文（毎回同じ声）
        v.begin("はい、なあに？").unwrap();
        assert_eq!(drain(&mut v).0, n);
    }
}

/// r116（r41-6 の残り）: 朝の一言・おかえりが、離れた 2 文に聞こえないこと
#[cfg(test)]
mod gather_tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// 作るのに 1 字 `make_per_char` ms かかり、声は 1 字 100 ms（1000 Hz で 100 標本）の作り手。時計は手で進める
    struct Slow {
        clock: Rc<Cell<u64>>,
        make_per_char: u64,
        job: Option<(usize, u64)>,
    }

    impl VoiceSource for Slow {
        fn name(&self) -> String {
            "slow".into()
        }
        fn begin(&mut self, text: &str) -> Result<(), String> {
            self.job = Some((text.chars().count(), self.clock.get()));
            Ok(())
        }
        fn poll(&mut self) -> VoiceChunk {
            match self.job {
                Some((n, at)) if self.clock.get() >= at + n as u64 * self.make_per_char => {
                    self.job = None;
                    VoiceChunk {
                        samples: vec![1000; n * 100],
                        rate: 1000,
                        done: true,
                    }
                }
                _ => VoiceChunk::default(),
            }
        }
    }

    /// 10 ms ごとに作り手を読み、渡された分を出口で続けて鳴らす。鳴った区間（始め・終わりの ms）の並び
    fn play(text: &str, make_per_char: u64, gather: Option<u64>) -> Vec<(u64, u64)> {
        let clock = Rc::new(Cell::new(0));
        let inner = Slow {
            clock: clock.clone(),
            make_per_char,
            job: None,
        };
        let mut v = SentenceSplit::new(inner, 8, true);
        v.begin(text).unwrap();
        let mut g = gather.map(Gather::new);
        let mut out: Vec<(u64, u64)> = Vec::new();
        for t in (0..120_000).step_by(10) {
            clock.set(t);
            let mut ch = v.poll();
            if let Some(g) = g.as_mut() {
                ch = g.push(ch, t);
            }
            if !ch.samples.is_empty() {
                let ms = ch.samples.len() as u64 * 1000 / ch.rate as u64;
                let start = out.last().map_or(t, |l| l.1.max(t));
                out.push((start, start + ms));
            }
            if ch.done {
                break;
            }
        }
        out
    }

    fn gaps(segs: &[(u64, u64)]) -> Vec<u64> {
        segs.windows(2).map(|w| w[1].0 - w[0].1).collect()
    }

    // 続きの話を添えたおかえり（r103 の実測の文）と、天気・予定の 3 文の朝の一言
    const RETURN: &str = "おかえり。猫と住める部屋、今どうやって探してるの？";
    const MORNING: &str =
        "おはよう、今日は晴れで2つの予定があるね。まず9時半に歯医者だ。天気は晴れで暖かいよ。";

    #[test]
    fn without_gathering_a_slow_maker_leaves_gaps_between_sentences() {
        // しばらく話さなかった後の作り手（1 字 200 ms で作る。声は 1 字 100 ms）。今までの流し方は、文の間が空く
        for text in [RETURN, MORNING] {
            let segs = play(text, 200, None);
            assert!(segs.len() >= 2, "{segs:?}");
            assert!(gaps(&segs).iter().any(|&g| g >= 300), "{text} {segs:?}");
        }
    }

    #[test]
    fn gathered_greeting_plays_as_one_voice_without_gaps() {
        for text in [RETURN, MORNING] {
            let n = text.chars().count() as u64;
            let segs = play(text, 200, Some(EXT_GATHER_MAX_MS));
            // 1 つの声として続けて鳴る（全部の字の声がそろう）
            assert_eq!(segs.len(), 1, "{segs:?}");
            assert_eq!(segs[0].1 - segs[0].0, n * 100);
            assert!(gaps(&segs).is_empty());
        }
    }

    #[test]
    fn a_fast_maker_or_a_single_sentence_sounds_the_same_as_before() {
        // 速い作り手（1 字 20 ms）では、今までも隙間はない。集めても声の長さは同じ
        let before = play(RETURN, 20, None);
        assert!(gaps(&before).iter().all(|&g| g == 0), "{before:?}");
        let after = play(RETURN, 20, Some(EXT_GATHER_MAX_MS));
        assert_eq!(after.len(), 1);
        let total = |s: &[(u64, u64)]| s.iter().map(|x| x.1 - x.0).sum::<u64>();
        assert_eq!(total(&before), total(&after));
        // 1 文だけの一言は、作り終えたときにそのまま渡す（待ち時間は増えない）
        let one = "おかえり、待ってたよ。";
        assert_eq!(SentenceSplit::<FakeVoice>::split(one, 8, true).len(), 1);
        assert_eq!(
            play(one, 200, None),
            play(one, 200, Some(EXT_GATHER_MAX_MS))
        );
    }

    #[test]
    fn gives_up_waiting_after_the_limit_and_then_passes_through() {
        let mut g = Gather::new(1_000);
        let c = |n: usize, done: bool| VoiceChunk {
            samples: vec![1; n],
            rate: 24_000,
            done,
        };
        // 集めている間は空（done ではない）。周波数は知らせる
        let o = g.push(c(10, false), 0);
        assert!(o.samples.is_empty() && !o.done && o.rate == 24_000);
        assert!(g.push(VoiceChunk::default(), 500).samples.is_empty());
        // 上限が来たら、集めた分を渡す
        let o = g.push(VoiceChunk::default(), 1_000);
        assert_eq!((o.samples.len(), o.done), (10, false));
        assert_eq!(g.released, Some(false));
        // その後は届いたまま
        let o = g.push(c(5, true), 1_200);
        assert_eq!((o.samples.len(), o.done), (5, true));
        // 作り終えたら上限より前でも渡す
        let mut g = Gather::new(1_000);
        g.push(c(3, false), 0);
        let o = g.push(c(4, true), 200);
        assert_eq!((o.samples.len(), o.done, g.pieces), (7, true, 2));
        assert_eq!((g.released, g.waited_ms(200)), (Some(true), Some(200)));
        // 声が 1 つも届かずに終わった（作れなかった）ときも、終わりは伝える
        let mut g = Gather::new(1_000);
        let o = g.push(
            VoiceChunk {
                done: true,
                ..VoiceChunk::default()
            },
            0,
        );
        assert!(o.done && o.samples.is_empty());
    }
}

/// 声の包み（CachedVoice・SentenceSplit・Fallback）が park / resume などを内側へ渡すことの確かめ
#[cfg(test)]
mod park_delegate_tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct SpyState {
        parked: bool,
        settled: bool,
        parks: usize,
        resumes: usize,
        fail_park: Option<String>,
        fail_resume: Option<String>,
        arm_joins: Vec<bool>,
        continue_afters: Vec<(String, String)>,
        continue_ret: bool,
        begin_fails: bool,
    }

    struct Spy(Rc<RefCell<SpyState>>);

    impl Spy {
        fn new() -> (Self, Rc<RefCell<SpyState>>) {
            let st = Rc::new(RefCell::new(SpyState {
                settled: true,
                ..SpyState::default()
            }));
            (Self(st.clone()), st)
        }
    }

    impl VoiceSource for Spy {
        fn name(&self) -> String {
            "spy".into()
        }
        fn begin(&mut self, _text: &str) -> Result<(), String> {
            let st = self.0.borrow();
            if st.begin_fails || st.parked {
                return Err("今は作れない".into());
            }
            Ok(())
        }
        fn poll(&mut self) -> VoiceChunk {
            VoiceChunk {
                done: true,
                ..VoiceChunk::default()
            }
        }
        fn arm_join(&mut self, on: bool) {
            self.0.borrow_mut().arm_joins.push(on);
        }
        fn continue_after(&mut self, early: &str, full: &str) -> bool {
            let mut st = self.0.borrow_mut();
            st.continue_afters.push((early.to_string(), full.to_string()));
            st.continue_ret
        }
        fn park(&mut self) -> Result<(), String> {
            let mut st = self.0.borrow_mut();
            st.parks += 1;
            if let Some(e) = st.fail_park.clone() {
                return Err(e);
            }
            st.parked = true;
            st.settled = false;
            Ok(())
        }
        fn resume(&mut self) -> Result<(), String> {
            let mut st = self.0.borrow_mut();
            st.resumes += 1;
            if let Some(e) = st.fail_resume.clone() {
                return Err(e);
            }
            st.parked = false;
            st.settled = true;
            Ok(())
        }
        fn is_parked(&self) -> bool {
            self.0.borrow().parked
        }
        fn park_settled(&self) -> bool {
            self.0.borrow().settled
        }
    }

    fn assert_park_roundtrip(v: &mut dyn VoiceSource, st: &Rc<RefCell<SpyState>>) {
        assert!(!v.is_parked());
        assert!(v.park_settled());

        // park の失敗をそのまま返す
        st.borrow_mut().fail_park = Some("止められない".into());
        assert_eq!(v.park(), Err("止められない".into()));
        assert!(!v.is_parked());
        st.borrow_mut().fail_park = None;

        // park が内側まで届き、is_parked / park_settled が内側を映す
        v.park().unwrap();
        assert!(v.is_parked());
        assert!(!v.park_settled());
        st.borrow_mut().settled = true;
        assert!(v.park_settled());

        // resume の失敗をそのまま返し、止まったまま
        st.borrow_mut().fail_resume = Some("戻せない".into());
        assert_eq!(v.resume(), Err("戻せない".into()));
        assert!(v.is_parked());
        st.borrow_mut().fail_resume = None;

        // resume で元に戻る
        v.resume().unwrap();
        assert!(!v.is_parked());
        assert!(v.park_settled());
    }

    #[test]
    fn each_wrapper_delegates_park_resume_is_parked_and_park_settled() {
        // CachedVoice
        let (spy, st) = Spy::new();
        let mut v = CachedVoice::new(spy);
        assert_park_roundtrip(&mut v, &st);

        // SentenceSplit
        let (spy, st) = Spy::new();
        let mut v = SentenceSplit::new(spy, 8, true);
        assert_park_roundtrip(&mut v, &st);

        // Fallback（主の声だけに渡し、予備の声は触らない）
        let (primary, p_st) = Spy::new();
        let (backup, b_st) = Spy::new();
        let mut v = Fallback::new(Box::new(primary), Box::new(backup), 48_000);
        assert_park_roundtrip(&mut v, &p_st);
        assert_eq!(b_st.borrow().parks, 0);
        assert_eq!(b_st.borrow().resumes, 0);
        assert!(!b_st.borrow().parked);
    }

    #[test]
    fn production_nesting_delegates_park_to_innermost_primary_voice() {
        // 本番（setup.rs + main.rs）と同じ重ね方:
        // CachedVoice(Box<SentenceSplit(Box<Fallback(Box<Irodori>, Box<SentenceSplit<OS>>)>)>)
        let (primary, p_st) = Spy::new();
        let (backup, b_st) = Spy::new();
        let backup_split: Box<dyn VoiceSource> = Box::new(SentenceSplit::new(backup, 4, true));
        let fb: Box<dyn VoiceSource> =
            Box::new(Fallback::new(Box::new(primary), backup_split, 48_000));
        let split: Box<dyn VoiceSource> = Box::new(SentenceSplit::new(fb, 8, true));
        let mut voice: Box<dyn VoiceSource> = Box::new(CachedVoice::new(split));

        assert_park_roundtrip(voice.as_mut(), &p_st);
        assert_eq!(p_st.borrow().parks, 2); // 失敗 1 回 + 成功 1 回
        assert_eq!(p_st.borrow().resumes, 2); // 失敗 1 回 + 成功 1 回
        assert_eq!(b_st.borrow().parks, 0, "予備の声は止めない");
        assert_eq!(b_st.borrow().resumes, 0, "予備の声は戻さない");
    }

    #[test]
    fn fallback_delegates_arm_join_and_continue_after_to_primary() {
        let (primary, p_st) = Spy::new();
        let (backup, b_st) = Spy::new();
        p_st.borrow_mut().continue_ret = true;
        let mut fb = Fallback::new(Box::new(primary), Box::new(backup), 48_000);

        fb.arm_join(true);
        fb.arm_join(false);
        assert_eq!(p_st.borrow().arm_joins, vec![true, false]);
        assert!(b_st.borrow().arm_joins.is_empty());

        assert!(fb.continue_after("早い。", "早い。続き。"));
        assert_eq!(
            p_st.borrow().continue_afters,
            vec![("早い。".to_string(), "早い。続き。".to_string())]
        );
        assert!(b_st.borrow().continue_afters.is_empty());

        // 代わりの声に切り替わっている間は主の声へ continue_after を渡さない
        p_st.borrow_mut().begin_fails = true;
        fb.begin("失敗する文。").unwrap();
        assert!(!fb.continue_after("失敗する文。", "失敗する文。続き。"));
        assert_eq!(p_st.borrow().continue_afters.len(), 1);
    }
}
