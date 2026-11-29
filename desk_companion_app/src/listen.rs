//! r17: マイクを常に開いておき、声の始まりと終わり（話し終え）を音の強さで見つけて、1 回分の発話として切り出す。
//!
//! - `Endpointer`: どの OS でも動く純粋な部分（箱でテストする）。20 ms の窓の強さを、静かなときの床（ゆっくり追う）と比べる
//! - `LiveMic`: cpal の既定の入力を開いたままにして、届いた分を `Endpointer` に渡す。話している間（自分の声）は `mute` で捨てる。
//!   `LiveMic::simulated` は WAV を実際の時間で流してマイクの代わりにする（マイクの無い Mac・確かめ用。止めている間は流すのも止める。
//!   本物のマイクと違い、話している間に流れる分を失わない。回ごとの入力を揃えるため）
//!   r132: 機器の誤りや、届くべき標本が一定時間来ないときは、既定の入力を開き直す（`--no-mic-reopen` で外す）
//!
//! 音声はメモリの中だけ（DC-ADR-3）。切り出した発話は聞き取りに渡したら消す（`RecWorker` が `wipe` する）。
//! 前置き（声の始まりより前の少し）のための溜め置きも、止めたとき・捨てたときに 0 で埋める。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use desk_companion_proto::audio::AudioBuffer;

#[derive(Debug, Clone, Copy)]
pub struct EndpointConfig {
    /// 強さを測る窓（ms）
    pub frame_ms: u64,
    /// 床からこれだけ（dB）上を「声」とみなす
    pub start_db: f32,
    /// 声の窓がこれだけ（ms）続いたら話し始めとみなす
    pub start_ms: u64,
    /// 声でない窓がこれだけ（ms）続いたら話し終えとみなす
    pub hang_ms: u64,
    /// 話し始めより前を、これだけ（ms）付けて渡す
    pub preroll_ms: u64,
    /// 声の部分がこれより短い発話は捨てる（咳・物音）
    pub min_voiced_ms: u64,
    /// 1 回の発話の上限（ms）。超えたら、そこで区切って渡す
    pub max_ms: u64,
    /// 床の下限（dB）。無音の機器で床が下がりすぎて、小さな雑音を声と取らないように
    pub floor_min_db: f32,
    /// r77: 話している途中でこれだけ（ms）黙ったら、そこまでの発話を `Pause` で知らせる（下見の聞き取り用）。0 で知らせない
    pub early_ms: u64,
    /// r118: 長い話しかけ（`--listen-long-ms`）。0 なら今まで通り `max_ms` で話し終えにする。`max_ms` より大きければ、
    /// `max_ms` ごとの区切りを `Part` で渡して聞き続け、話し終え（またはこの長さ）で 1 つのターンにする
    pub long_ms: u64,
    /// r135: 話している途中でこれだけ（ms）黙ったら `Breath` で知らせる（聞いている間のあいづち用）。0 で知らせない。
    /// 話し終えまでの黙り（`hang_ms`、延ばしたときはその長さ）より短いときだけ
    pub breath_ms: u64,
}

/// r135: あいづちの音を鳴らしている間（`Endpointer::hold`）、マイクの音はこの倍率に弱めて発話に残す（捨てない）。
/// 自分のあいづちの回り込みが聞き取りに混ざりにくく、相手が重ねて話した言葉は残す
pub const HOLD_GAIN: f32 = 0.25;

/// r118: 区切りが上限（`max_ms`）に来たとき、これだけ（ms）前までに短い間（`LONG_CUT_GAP_MS` 黙った所）があれば、
/// そこで切る（言葉の途中で切らないため）。切った後ろは次の区切りの頭に残す。上限に来るまでは切らない（話し終えと区別できないため）
pub const LONG_CUT_LOOK_MS: u64 = 4_000;
/// r118: 区切りに使う間（ms）
pub const LONG_CUT_GAP_MS: u64 = 160;
/// r118: `--listen-long-ms` の範囲（ms）
pub const LONG_MS_MAX: u64 = 60_000;

/// r118: 長い話しかけで、前の区切りに続く発話（`Pause`・`Utterance`）の印
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Joined {
    /// 話し始めごとの番号（聞き取りの側で、同じターンの区切りの文だけをつなぐ）
    pub turn: u64,
    /// 前に渡した区切りの数
    pub parts: u32,
    /// 前に渡した区切りの長さの合計（ms）
    pub prior_ms: u64,
}

impl Default for EndpointConfig {
    fn default() -> Self {
        Self {
            frame_ms: 20,
            start_db: 12.0,
            start_ms: 160,
            hang_ms: 700,
            preroll_ms: 300,
            min_voiced_ms: 300,
            max_ms: 15_000,
            floor_min_db: -60.0,
            early_ms: 0,
            long_ms: 0,
            breath_ms: 0,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum EndpointEvent {
    /// 話し始めた（表情を「聞いている」にするのに使う）
    Started,
    /// 話し終えた。発話（前置きを含む）と、声の部分の長さ（ms）
    /// r46: `voiced_db` は声の窓だけの RMS（dBFS）。数値だけで、音そのものは含まない
    /// r118: `joined` は長い話しかけで前の区切りに続くとき（`voiced_ms` はターン全体の声の長さ）。
    /// `cut` は黙ったからではなく長さの上限（`max_ms`、長い話しかけでは `long_ms`）で切ったとき
    Utterance {
        audio: AudioBuffer,
        voiced_ms: u64,
        voiced_db: f32,
        joined: Option<Joined>,
        cut: bool,
    },
    /// 声が短すぎて捨てた（声の部分の長さ ms）
    Dropped { voiced_ms: u64 },
    /// r77: 話している途中で `early_ms` 黙った。ここまでの発話の写し（下見の聞き取りに渡し、済んだら消す）と、その間の番号。
    /// 番号は `end_now`・`extend_hang` に渡す（相手が話し直したら番号が変わり、古い下見の結果は効かない）
    /// r118: `joined` は長い話しかけで前の区切りに続くとき（`audio` は今の区切りの分だけ）
    Pause {
        audio: AudioBuffer,
        seq: u64,
        joined: Option<Joined>,
    },
    /// r118: 長い話しかけ（`long_ms`）の区切り。話し終えにせず聞き続ける。`turn` は話し始めの番号、`n` は 1 から数えた区切りの番号
    Part {
        audio: AudioBuffer,
        turn: u64,
        n: u32,
    },
    /// r135: 話している途中で `breath_ms` 黙った（息継ぎ）。`turn` は話し始めの番号、`talk_ms` は話し始めから
    /// （前置きを除き、長い話しかけでは前の区切りも含めた）ここまでの長さ。音は含まない
    Breath { turn: u64, talk_ms: u64 },
}

/// r46: 二乗和とサンプル数から RMS（dBFS、i16 の最大を 0 dB）。数が 0 なら -100。
pub fn rms_dbfs(sq: f64, n: u64) -> f32 {
    if n == 0 {
        return -100.0;
    }
    (20.0 * ((sq / n as f64).sqrt() / 32768.0 + 1e-9).log10()) as f32
}

/// 音の強さで話し始め・話し終えを見つける。
pub struct Endpointer {
    cfg: EndpointConfig,
    rate: u32,
    frame_len: usize,
    /// 窓に満たない端数
    partial: Vec<i16>,
    /// 話していないときの前置きの溜め置き（窓ごと）
    pre: VecDeque<Vec<i16>>,
    /// 話している間の発話
    utt: Vec<i16>,
    in_speech: bool,
    run_voiced: u64,
    run_silent: u64,
    voiced_ms: u64,
    /// r46: 声の窓の二乗和とサンプル数（話し始め前の連続した声の窓の分と、話している間の分）
    run_sq: f64,
    run_n: u64,
    voiced_sq: f64,
    voiced_n: u64,
    floor_db: f32,
    pub last_db: f32,
    /// r69: 窓ごとの強さ（dB）を貯める（`echo-check` だけが使う。音そのものは貯めない）
    pub trace: Option<Vec<f32>>,
    /// r77: この発話の話し終えまでの黙り（ms）。始めは `hang_ms`、下見で「途中らしい」なら延ばす
    hang_now: u64,
    /// r77: `Pause` の番号（知らせるたびに 1 足す）
    pause_seq: u64,
    /// r118: 話し始めの番号（話し始めるたびに 1 足す）
    turn_seq: u64,
    /// r118: このターンで前に渡した区切りの数と長さ（ms）
    parts: u32,
    prior_ms: u64,
    /// r118: 区切りに使える間の位置（`utt` の中の標本の位置。上限の `LONG_CUT_LOOK_MS` 前より後の、最後の間）
    gap_at: Option<usize>,
    /// r135: 話し始めからここまでの長さ（ms。区切りをまたいで数える）
    talk_ms: u64,
    /// r135: あいづちの音のために、声・黙りを数えない残り（ms）と、その間に声の窓があったか
    hold_left: u64,
    hold_voiced: bool,
}

impl Endpointer {
    pub fn new(rate: u32, cfg: EndpointConfig) -> Self {
        let frame_len = (rate as u64 * cfg.frame_ms / 1000).max(1) as usize;
        Self {
            cfg,
            rate,
            frame_len,
            partial: Vec::new(),
            pre: VecDeque::new(),
            utt: Vec::new(),
            in_speech: false,
            run_voiced: 0,
            run_silent: 0,
            voiced_ms: 0,
            run_sq: 0.0,
            run_n: 0,
            voiced_sq: 0.0,
            voiced_n: 0,
            floor_db: -50.0,
            last_db: -100.0,
            trace: None,
            hang_now: cfg.hang_ms,
            pause_seq: 0,
            turn_seq: 0,
            parts: 0,
            prior_ms: 0,
            gap_at: None,
            talk_ms: 0,
            hold_left: 0,
            hold_voiced: false,
        }
    }

    /// r135: あいづちの音を鳴らす間（`ms`）。この間の窓は発話に残す（`HOLD_GAIN` に弱める）が、声・黙りに数えない
    /// （あいづちの音で話し始め・話し終え・下見・区切りの間を見つけない）。その間に声の窓があれば、明けたときに黙りを 0 から
    /// 数え直す（相手が重ねて話していたら、話し終えを早めない）。`reset` で消える（話し終えでは消えない。
    /// 鳴らしている途中で話し終えにしても、残りの音で次の話し始めを見つけない）
    pub fn hold(&mut self, ms: u64) {
        if self.hold_left == 0 {
            self.hold_voiced = false;
        }
        self.hold_left = self.hold_left.max(ms);
    }

    /// r135: あいづちの音のために数えないでいる間か
    pub fn holding(&self) -> bool {
        self.hold_left > 0
    }

    /// r79: 話し始めてからここまでの声の部分の長さ（ms）。話していなければ 0
    pub fn voiced_ms_so_far(&self) -> u64 {
        if self.in_speech {
            self.voiced_ms
        } else {
            0
        }
    }

    /// r77: 下見で「言い終えらしい」とき。`seq` の間がまだ続いている（話し直していない）なら、ここで話し終えにする
    pub fn end_now(&mut self, seq: u64) -> Option<EndpointEvent> {
        (self.in_speech && self.pause_seq == seq && self.run_silent > 0).then(|| self.finish(false))
    }

    /// r77: 下見で「途中らしい」とき。`seq` の間がまだ続いているなら、この発話の話し終えまでの黙りを `ms` にする
    pub fn extend_hang(&mut self, seq: u64, ms: u64) -> bool {
        let ok = self.in_speech && self.pause_seq == seq && self.run_silent > 0;
        if ok {
            self.hang_now = self.hang_now.max(ms);
        }
        ok
    }

    pub fn floor_db(&self) -> f32 {
        self.floor_db
    }

    pub fn in_speech(&self) -> bool {
        self.in_speech
    }

    /// r54: 話し始めてからここまでの声の窓の RMS（dBFS）。話していなければ -100
    pub fn voiced_db_so_far(&self) -> f32 {
        if self.in_speech {
            rms_dbfs(self.voiced_sq, self.voiced_n)
        } else {
            -100.0
        }
    }

    /// 届いた分を渡す。見つかった知らせを返す。
    pub fn push(&mut self, samples: &[i16]) -> Vec<EndpointEvent> {
        let mut ev = Vec::new();
        self.partial.extend_from_slice(samples);
        while self.partial.len() >= self.frame_len {
            let frame: Vec<i16> = self.partial.drain(..self.frame_len).collect();
            if let Some(e) = self.frame(frame) {
                ev.push(e);
            }
        }
        ev
    }

    fn frame(&mut self, frame: Vec<i16>) -> Option<EndpointEvent> {
        let fm = self.cfg.frame_ms;
        let frame_n = frame.len() as u64;
        let sq = frame.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>();
        let rms = (sq / frame.len() as f64).sqrt();
        let db = (20.0 * (rms / 32768.0 + 1e-9).log10()) as f32;
        self.last_db = db;
        if let Some(t) = self.trace.as_mut() {
            t.push(db);
        }
        let voiced = db > self.floor_db + self.cfg.start_db;
        // r135: あいづちの音を鳴らしている間。音は弱めて残し、声・黙り・床に数えない
        let held = self.hold_left > 0;
        let mut frame = frame;
        if held {
            self.hold_left = self.hold_left.saturating_sub(fm);
            self.hold_voiced |= voiced;
            for x in frame.iter_mut() {
                *x = (*x as f32 * HOLD_GAIN) as i16;
            }
        }
        if !self.in_speech {
            if held {
                // 話していない間は話し始めにしない（溜め置きにだけ入れる）
                self.pre.push_back(frame);
                let keep = (self.cfg.preroll_ms + self.cfg.start_ms) / fm + 1;
                while self.pre.len() as u64 > keep {
                    if let Some(mut f) = self.pre.pop_front() {
                        f.fill(0);
                    }
                }
                self.run_voiced = 0;
                self.run_sq = 0.0;
                self.run_n = 0;
                return None;
            }
            // 床は静かな窓でゆっくり追う（下がるときは速く、上がるときはゆっくり）
            if !voiced {
                let k = if db < self.floor_db { 0.3 } else { 0.02 };
                self.floor_db =
                    (self.floor_db + k * (db - self.floor_db)).max(self.cfg.floor_min_db);
            }
            self.pre.push_back(frame);
            let keep = (self.cfg.preroll_ms + self.cfg.start_ms) / fm + 1;
            while self.pre.len() as u64 > keep {
                if let Some(mut f) = self.pre.pop_front() {
                    f.fill(0);
                }
            }
            self.run_voiced = if voiced { self.run_voiced + fm } else { 0 };
            if voiced {
                self.run_sq += sq;
                self.run_n += frame_n;
            } else {
                self.run_sq = 0.0;
                self.run_n = 0;
            }
            if self.run_voiced >= self.cfg.start_ms {
                self.in_speech = true;
                self.turn_seq += 1;
                self.parts = 0;
                self.prior_ms = 0;
                self.gap_at = None;
                self.voiced_sq = std::mem::take(&mut self.run_sq);
                self.voiced_n = std::mem::take(&mut self.run_n);
                self.run_silent = 0;
                self.voiced_ms = self.run_voiced;
                self.talk_ms = self.run_voiced;
                for mut f in self.pre.drain(..) {
                    self.utt.extend_from_slice(&f);
                    f.fill(0);
                }
                return Some(EndpointEvent::Started);
            }
            return None;
        }
        self.utt.extend_from_slice(&frame);
        self.talk_ms += fm;
        if held {
            if self.hold_left == 0 && self.hold_voiced {
                // 明けた。鳴らしている間に声の窓があった（相手が重ねて話した・回り込み）ので、黙りは 0 から数え直す
                self.run_silent = 0;
            }
            // 長さの上限だけは見る（区切りの間は探さない・下見・息継ぎは知らせない）
            let len_ms = self.utt.len() as u64 * 1000 / self.rate as u64;
            if self.cfg.long_ms > self.cfg.max_ms {
                if self.prior_ms + len_ms >= self.cfg.long_ms {
                    return Some(self.finish(true));
                }
                if len_ms >= self.cfg.max_ms {
                    return Some(self.part());
                }
            } else if len_ms >= self.cfg.max_ms {
                return Some(self.finish(true));
            }
            return None;
        }
        if voiced {
            self.run_silent = 0;
            self.voiced_ms += fm;
            self.voiced_sq += sq;
            self.voiced_n += frame_n;
        } else {
            self.run_silent += fm;
        }
        let len_ms = self.utt.len() as u64 * 1000 / self.rate as u64;
        if self.run_silent >= self.hang_now {
            return Some(self.finish(false));
        }
        if self.cfg.long_ms > self.cfg.max_ms {
            // r118: 長い話しかけ。全体が上限に来たら切って話し終え、区切りの上限（またはその手前の短い間）では区切って聞き続ける
            if self.prior_ms + len_ms >= self.cfg.long_ms {
                return Some(self.finish(true));
            }
            if !voiced
                && self.run_silent >= LONG_CUT_GAP_MS
                && len_ms + LONG_CUT_LOOK_MS >= self.cfg.max_ms
            {
                self.gap_at = Some(self.utt.len());
            }
            if len_ms >= self.cfg.max_ms {
                return Some(self.part());
            }
        } else if len_ms >= self.cfg.max_ms {
            return Some(self.finish(true));
        }
        let e = self.cfg.early_ms;
        if e > 0
            && !voiced
            && self.run_silent >= e
            && self.run_silent < e + fm
            && e < self.hang_now
            && self.voiced_ms >= self.cfg.min_voiced_ms
        {
            self.pause_seq += 1;
            return Some(EndpointEvent::Pause {
                audio: AudioBuffer::new(self.rate, self.utt.clone()),
                seq: self.pause_seq,
                joined: self.joined(),
            });
        }
        let b = self.cfg.breath_ms;
        if b > 0
            && !voiced
            && self.run_silent >= b
            && self.run_silent < b + fm
            && b < self.hang_now
            && self.voiced_ms >= self.cfg.min_voiced_ms
        {
            return Some(EndpointEvent::Breath {
                turn: self.turn_seq,
                talk_ms: self.talk_ms.saturating_sub(self.run_silent),
            });
        }
        None
    }

    /// r118: 前に区切りを渡していれば、その印
    fn joined(&self) -> Option<Joined> {
        (self.parts > 0).then_some(Joined {
            turn: self.turn_seq,
            parts: self.parts,
            prior_ms: self.prior_ms,
        })
    }

    /// r118: ここまでの区切りを渡して、話し続けている扱いのまま次の区切りを聞く。声の長さ・強さ・黙りは数え続ける。
    /// 下見の番号を進める（区切りの前の下見の結果では、話し終えにしない・待ちを延ばさない）
    fn part(&mut self) -> EndpointEvent {
        let at = self.gap_at.take().unwrap_or(self.utt.len());
        let rest = self.utt.split_off(at);
        let head = std::mem::replace(&mut self.utt, rest);
        self.parts += 1;
        self.prior_ms += head.len() as u64 * 1000 / self.rate as u64;
        self.pause_seq += 1;
        EndpointEvent::Part {
            audio: AudioBuffer::new(self.rate, head),
            turn: self.turn_seq,
            n: self.parts,
        }
    }

    fn finish(&mut self, cut: bool) -> EndpointEvent {
        let joined = self.joined();
        self.parts = 0;
        self.prior_ms = 0;
        self.gap_at = None;
        self.in_speech = false;
        self.hang_now = self.cfg.hang_ms;
        self.run_voiced = 0;
        self.run_silent = 0;
        self.talk_ms = 0;
        let voiced_ms = std::mem::take(&mut self.voiced_ms);
        let vsq = std::mem::take(&mut self.voiced_sq);
        let vn = std::mem::take(&mut self.voiced_n);
        self.run_sq = 0.0;
        self.run_n = 0;
        let voiced_db = rms_dbfs(vsq, vn);
        let samples = std::mem::take(&mut self.utt);
        if voiced_ms < self.cfg.min_voiced_ms {
            let mut s = samples;
            s.fill(0);
            return EndpointEvent::Dropped { voiced_ms };
        }
        EndpointEvent::Utterance {
            audio: AudioBuffer::new(self.rate, samples),
            voiced_ms,
            voiced_db,
            joined,
            cut,
        }
    }

    /// 途中の発話・前置きを捨てる（話している間の自分の声を聞かないため）。床は残す。
    pub fn reset(&mut self) {
        self.partial.fill(0);
        self.partial.clear();
        self.partial.shrink_to_fit();
        for mut f in self.pre.drain(..) {
            f.fill(0);
        }
        self.pre.shrink_to_fit();
        self.utt.fill(0);
        self.utt.clear();
        self.utt.shrink_to_fit();
        self.in_speech = false;
        self.run_voiced = 0;
        self.run_silent = 0;
        self.voiced_ms = 0;
        self.hang_now = self.cfg.hang_ms;
        self.parts = 0;
        self.prior_ms = 0;
        self.gap_at = None;
        self.talk_ms = 0;
        self.hold_left = 0;
        self.hold_voiced = false;
    }

    #[cfg(test)]
    fn utt_capacity(&self) -> usize {
        self.utt.capacity()
    }
}

/// r170: マイクの溜めの上限（これより古いは取り出される前に捨てる。live のループではふつう数十 ms 分しか残らない）
pub const PENDING_CAP_MS: u64 = 30_000;

/// r132: 流れが止まったとみなすまでの時間（マイクは開いているのに、コールバックが来ない）
pub const MIC_STALL: Duration = Duration::from_secs(5);
/// r132: 開き直しの待ちの上限
pub const MIC_BACKOFF_CAP: Duration = Duration::from_secs(15);

/// r132: 失敗したあとの待ち。1 秒、2 秒、5 秒、その後は 15 秒で止める。
/// `prev` は直前の待ち（初回は 0）。
pub fn next_mic_backoff(prev: Duration) -> Duration {
    let next = if prev < Duration::from_secs(1) {
        Duration::from_secs(1)
    } else if prev < Duration::from_secs(2) {
        Duration::from_secs(2)
    } else if prev < Duration::from_secs(5) {
        Duration::from_secs(5)
    } else {
        MIC_BACKOFF_CAP
    };
    if next > MIC_BACKOFF_CAP {
        MIC_BACKOFF_CAP
    } else {
        next
    }
}

/// r132: 最後のコールバック（または開けた時刻）から `stall` 以上たっているか。
/// `last_cb` がまだ無いときは、開けた時刻から数える。
pub fn mic_stalled(
    last_cb: Option<Instant>,
    opened_at: Instant,
    now: Instant,
    stall: Duration,
) -> bool {
    let beat = last_cb.unwrap_or(opened_at);
    now.saturating_duration_since(beat) >= stall
}

/// 既定の入力の機器を開いたままにする。届いた分は溜めておき、`poll` で `Endpointer` に渡す。
enum Source {
    Device {
        _stream: Stream,
    },
    /// WAV をつないだもの（前後に静かな間を入れる）を、実際の時間で流す
    Sim {
        data: Vec<i16>,
        pos: usize,
        last: Instant,
    },
    /// r132: 開き直しに失敗した・機器が外れたあと（次の開き直しまで待つ）
    Dead,
}

pub struct LiveMic {
    src: Source,
    pending: Arc<Mutex<Vec<i16>>>,
    muted: Arc<AtomicBool>,
    /// r132: 入力のコールバックが最後に来た時刻（ミュート中も更新する。流れが生きているかの印）
    last_cb: Arc<Mutex<Option<Instant>>>,
    /// r132: cpal の誤りのコールバックが書いた文
    stream_err: Arc<Mutex<Option<String>>>,
    ep: Endpointer,
    ep_cfg: EndpointConfig,
    pub describe: String,
    pub rate: u32,
    /// 届いた標本の数・その中の最大の強さ（許可が無いと 0 ばかりになるので、その見分けに使う）
    pub received: u64,
    pub peak: i16,
    opened_at: Instant,
    backoff: Duration,
    next_try: Option<Instant>,
    reopen_count: u32,
    /// `--discord-audio`: 通話の間は、機器の音の代わりに届いた声を使う
    discord: crate::discord_audio::MicTap,
}

impl LiveMic {
    pub fn open_default(cfg: EndpointConfig) -> Result<Self, String> {
        let pending = Arc::new(Mutex::new(Vec::new()));
        let muted = Arc::new(AtomicBool::new(false));
        let last_cb = Arc::new(Mutex::new(None));
        let stream_err = Arc::new(Mutex::new(None));
        let (stream, describe, rate) = open_stream(
            pending.clone(),
            muted.clone(),
            last_cb.clone(),
            stream_err.clone(),
        )?;
        let now = Instant::now();
        Ok(Self {
            src: Source::Device { _stream: stream },
            pending,
            muted,
            last_cb,
            stream_err,
            ep: Endpointer::new(rate, cfg),
            ep_cfg: cfg,
            describe,
            rate,
            received: 0,
            peak: 0,
            opened_at: now,
            backoff: Duration::ZERO,
            next_try: None,
            reopen_count: 0,
            discord: Default::default(),
        })
    }

    /// WAV（同じ標本化周波数）を、それぞれの前後に `gap_ms` の静かな間（小さな雑音）を入れてつなぎ、実際の時間で流す。
    pub fn simulated(
        clips: &[AudioBuffer],
        gap_ms: u64,
        cfg: EndpointConfig,
    ) -> Result<Self, String> {
        let rate = clips
            .first()
            .map(|c| c.sample_rate())
            .ok_or("流す WAV が無い")?;
        if clips.iter().any(|c| c.sample_rate() != rate) {
            return Err("流す WAV の標本化周波数が揃っていない".into());
        }
        let gap: Vec<i16> = (0..rate as u64 * gap_ms / 1000)
            .map(|i| if i % 2 == 0 { 20 } else { -20 })
            .collect();
        let mut data = gap.clone();
        for c in clips {
            data.extend_from_slice(c.samples());
            data.extend_from_slice(&gap);
        }
        let describe = format!(
            "WAV をマイクの代わりに流す（{} 本、{rate}Hz、間 {gap_ms} ms、全体 {} ms）",
            clips.len(),
            data.len() as u64 * 1000 / rate as u64
        );
        let now = Instant::now();
        Ok(Self {
            src: Source::Sim {
                data,
                pos: 0,
                last: now,
            },
            pending: Arc::new(Mutex::new(Vec::new())),
            muted: Arc::new(AtomicBool::new(false)),
            last_cb: Arc::new(Mutex::new(None)),
            stream_err: Arc::new(Mutex::new(None)),
            ep: Endpointer::new(rate, cfg),
            ep_cfg: cfg,
            describe,
            rate,
            received: 0,
            peak: 0,
            opened_at: now,
            backoff: Duration::ZERO,
            next_try: None,
            reopen_count: 0,
            discord: Default::default(),
        })
    }

    /// 流す WAV を流し終えたか（本物のマイクでは常に false）
    pub fn exhausted(&self) -> bool {
        matches!(&self.src, Source::Sim { data, pos, .. } if *pos >= data.len())
    }

    /// 流す分を、前に見た時から経った時間だけ進める（止めている間は進めない）
    fn advance_sim(&mut self) {
        if self.is_muted() {
            return;
        }
        if let Source::Sim { data, pos, last } = &mut self.src {
            let now = Instant::now();
            let n = (now.duration_since(*last).as_micros() as u64 * self.rate as u64 / 1_000_000)
                as usize;
            if n == 0 {
                return;
            }
            *last = now;
            let end = (*pos + n).min(data.len());
            if let Ok(mut p) = self.pending.lock() {
                p.extend_from_slice(&data[*pos..end]);
            }
            *pos = end;
        }
    }

    /// 自分が話している間は捨てる。戻すときは途中の分も捨ててから聞き始める。
    pub fn set_muted(&mut self, m: bool) {
        if self.muted.swap(m, Ordering::SeqCst) != m {
            self.drain_discard();
            self.ep.reset();
            // 流す WAV は止めていた間を飛ばさない（戻した時から数え直す）
            if let Source::Sim { last, .. } = &mut self.src {
                *last = Instant::now();
            }
        }
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::SeqCst)
    }

    fn drain_discard(&mut self) {
        if let Ok(mut p) = self.pending.lock() {
            p.fill(0);
            p.clear();
            p.shrink_to_fit();
        }
    }

    /// r162: `companion asr-eval` の録音用。届いた分をそのまま渡す（話し始め・話し終えは見ない。live は使わない）。
    /// 止めている間は捨てる
    pub fn take_raw(&mut self) -> Vec<i16> {
        self.advance_sim();
        let mut chunk = match self.pending.lock() {
            Ok(mut p) => std::mem::take(&mut *p),
            Err(_) => return Vec::new(),
        };
        if self.is_muted() {
            chunk.fill(0);
            return Vec::new();
        }
        self.received += chunk.len() as u64;
        self.peak = self
            .peak
            .max(chunk.iter().map(|s| s.saturating_abs()).max().unwrap_or(0));
        chunk
    }

    /// 届いた分を見る。
    pub fn poll(&mut self) -> Vec<EndpointEvent> {
        self.advance_sim();
        let mut chunk = match self.pending.lock() {
            Ok(mut p) => std::mem::take(&mut *p),
            Err(_) => return Vec::new(),
        };
        if let Some(remote) = self.discord.take(self.rate) {
            chunk.fill(0);
            chunk = remote;
        }
        if self.is_muted() {
            chunk.fill(0);
            return Vec::new();
        }
        self.received += chunk.len() as u64;
        self.peak = self
            .peak
            .max(chunk.iter().map(|s| s.saturating_abs()).max().unwrap_or(0));
        let mut ev = self.ep.push(&chunk);
        chunk.fill(0);
        // r77: 流す WAV が話し始めの途中で尽きたら、そこを話し終えにする（WAV の後ろの間が `hang_ms` より短いと、
        // 話し終えが来ずに待ち続けていた。--barge-in と短い --mic-gap で見つかった。本物のマイクでは起きない）
        if self.exhausted() && self.ep.in_speech() {
            ev.push(self.ep.finish(false));
        }
        ev
    }

    pub fn level_db(&self) -> f32 {
        self.ep.last_db
    }

    pub fn floor_db(&self) -> f32 {
        self.ep.floor_db()
    }

    /// r69: 窓ごとの強さを貯め始める（`echo-check` 用。強さの数だけで、音は貯めない）
    pub fn trace_levels(&mut self, on: bool) {
        self.ep.trace = on.then(Vec::new);
    }

    /// r69: 貯めた窓ごとの強さを受け取る（受け取ると空になる）
    pub fn take_levels(&mut self) -> Vec<f32> {
        self.ep
            .trace
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// 窓の長さ（ms）
    pub fn frame_ms(&self) -> u64 {
        self.ep.cfg.frame_ms
    }

    pub fn in_speech(&self) -> bool {
        self.ep.in_speech()
    }

    /// r79: 話し始めてからここまでの声の部分の長さ（ms）。話していなければ 0
    pub fn voiced_ms_so_far(&self) -> u64 {
        self.ep.voiced_ms_so_far()
    }

    /// r77: 下見の結果で、ここで話し終えにする（`Endpointer::end_now`）
    pub fn end_now(&mut self, seq: u64) -> Option<EndpointEvent> {
        self.ep.end_now(seq)
    }

    /// r77: 下見の結果で、この発話の話し終えまでの黙りを延ばす（`Endpointer::extend_hang`）
    pub fn extend_hang(&mut self, seq: u64, ms: u64) -> bool {
        self.ep.extend_hang(seq, ms)
    }

    /// r54: 話し始めてからの声の強さ（割り込みの判定用）
    pub fn voiced_db_so_far(&self) -> f32 {
        self.ep.voiced_db_so_far()
    }

    /// r135: あいづちの音を鳴らす間、マイクの音を弱めて残し、声・黙りに数えない（`Endpointer::hold`）
    pub fn hold(&mut self, ms: u64) {
        self.ep.hold(ms)
    }

    /// r132: 開き直した回数（成功した分。終わりのまとめ用）
    pub fn reopen_count(&self) -> u32 {
        self.reopen_count
    }

    /// r132: 機器の誤りや流れの停止を見て、必要なら既定の入力を開き直す。WAV の入力では何もしない。
    /// 失敗しても落とさず、待ちを空けてまた試す。記録の文を返す。
    pub fn maintain(&mut self) -> Vec<String> {
        if matches!(self.src, Source::Sim { .. }) {
            return Vec::new();
        }
        let now = Instant::now();
        let err = self.stream_err.lock().ok().and_then(|mut g| g.take());
        let stalled = mic_stalled(
            self.last_cb.lock().ok().and_then(|g| *g),
            self.opened_at,
            now,
            MIC_STALL,
        );
        if err.is_none() && !stalled {
            return Vec::new();
        }
        if self.next_try.is_some_and(|t| now < t) {
            return Vec::new();
        }
        let mut lines = Vec::new();
        if let Some(e) = err {
            lines.push(format!("マイクの誤り: {e}。開き直す"));
        } else {
            let beat = self
                .last_cb
                .lock()
                .ok()
                .and_then(|g| *g)
                .unwrap_or(self.opened_at);
            let secs = now.saturating_duration_since(beat).as_secs();
            lines.push(format!(
                "マイクの流れが止まった（{secs} 秒届かない）。開き直す"
            ));
        }
        match self.reopen_device() {
            Ok(()) => {
                self.reopen_count = self.reopen_count.saturating_add(1);
                self.backoff = Duration::ZERO;
                self.next_try = None;
                lines.push(format!(
                    "マイクを開き直した: {}（{} 回目）",
                    self.describe, self.reopen_count
                ));
            }
            Err(e) => {
                self.backoff = next_mic_backoff(self.backoff);
                self.next_try = Some(now + self.backoff);
                lines.push(format!(
                    "マイクを開き直せない: {e}（{} 秒後にまた試す）",
                    self.backoff.as_secs()
                ));
            }
        }
        lines
    }

    fn reopen_device(&mut self) -> Result<(), String> {
        self.drain_discard();
        self.ep.reset();
        self.src = Source::Dead;
        let (stream, describe, rate) = open_stream(
            self.pending.clone(),
            self.muted.clone(),
            self.last_cb.clone(),
            self.stream_err.clone(),
        )?;
        if rate != self.rate {
            self.ep = Endpointer::new(rate, self.ep_cfg);
            self.rate = rate;
        }
        self.src = Source::Device { _stream: stream };
        self.describe = describe;
        let now = Instant::now();
        self.opened_at = now;
        if let Ok(mut g) = self.last_cb.lock() {
            *g = Some(now);
        }
        if let Ok(mut g) = self.stream_err.lock() {
            *g = None;
        }
        Ok(())
    }

    /// 試験用: 流れが止まったことにする（コールバックが来ない形）
    #[cfg(test)]
    fn force_stall_from(&mut self, opened_at: Instant) {
        self.opened_at = opened_at;
        if let Ok(mut g) = self.last_cb.lock() {
            *g = None;
        }
        if !matches!(self.src, Source::Sim { .. }) {
            self.src = Source::Dead;
        }
    }
}

impl Drop for LiveMic {
    fn drop(&mut self) {
        self.drain_discard();
        self.ep.reset();
        if let Source::Sim { data, .. } = &mut self.src {
            data.fill(0);
        }
    }
}

fn open_stream(
    pending: Arc<Mutex<Vec<i16>>>,
    muted: Arc<AtomicBool>,
    last_cb: Arc<Mutex<Option<Instant>>>,
    stream_err: Arc<Mutex<Option<String>>>,
) -> Result<(Stream, String, u32), String> {
    let host = cpal::default_host();
    // 入力の無い Mac（mini など）では既定の入力が壊れた機器（!obj）で返ることがあるので、入力の機器の数を先に見る
    let inputs = host.input_devices().map(|d| d.count()).unwrap_or(0);
    if inputs == 0 {
        return Err(
            "入力の機器（マイク）が見つからない。マイクをつないでから、もう一度動かしてください（確かめだけなら --mic-wav）"
                .into(),
        );
    }
    let device = host
        .default_input_device()
        .ok_or("入力の機器（マイク）が無い")?;
    let sup = device.default_input_config().map_err(|e| e.to_string())?;
    let format = sup.sample_format();
    let config: StreamConfig = sup.into();
    let describe = format!(
        "{} {:?} {}Hz {}ch",
        device.id().map(|i| i.to_string()).unwrap_or_default(),
        format,
        config.sample_rate,
        config.channels
    );
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &config, pending, muted, last_cb, stream_err),
        SampleFormat::I16 => build::<i16>(&device, &config, pending, muted, last_cb, stream_err),
        SampleFormat::I32 => build::<i32>(&device, &config, pending, muted, last_cb, stream_err),
        SampleFormat::U16 => build::<u16>(&device, &config, pending, muted, last_cb, stream_err),
        other => Err(format!("扱っていない形式: {other:?}")),
    }?;
    stream
        .play()
        .map_err(|e| format!("マイクを始められない: {e}"))?;
    Ok((stream, describe, config.sample_rate))
}

/// 先頭から捨てて `cap` 標本以下にする（捨てた分は 0 にしてから消す）。
pub(crate) fn trim_pending(buf: &mut Vec<i16>, cap: usize) {
    if cap == 0 {
        buf.fill(0);
        buf.clear();
        buf.shrink_to_fit();
        return;
    }
    if buf.len() <= cap {
        return;
    }
    let extra = buf.len() - cap;
    buf[..extra].fill(0);
    buf.drain(..extra);
}

fn build<T: SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    pending: Arc<Mutex<Vec<i16>>>,
    muted: Arc<AtomicBool>,
    last_cb: Arc<Mutex<Option<Instant>>>,
    stream_err: Arc<Mutex<Option<String>>>,
) -> Result<Stream, String>
where
    f32: FromSample<T>,
{
    let ch = config.channels as usize;
    let rate = config.sample_rate;
    device
        .build_input_stream::<T, _, _>(
            *config,
            move |input: &[T], _| {
                // ミュート中でも流れが生きている印は残す（話している間に開き直しと誤らないように）
                if let Ok(mut t) = last_cb.lock() {
                    *t = Some(Instant::now());
                }
                if muted.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(mut d) = pending.lock() {
                    // チャンネルの平均で 1ch に
                    for frame in input.chunks(ch) {
                        let v: f32 =
                            frame.iter().map(|x| x.to_sample::<f32>()).sum::<f32>() / ch as f32;
                        d.push((v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
                    }
                    let cap = (rate as u64 * PENDING_CAP_MS / 1000) as usize;
                    trim_pending(&mut d, cap.max(1));
                }
            },
            move |e| {
                if let Ok(mut g) = stream_err.lock() {
                    *g = Some(e.to_string());
                }
            },
            None,
        )
        .map_err(|e| format!("マイクを開けない: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: u32 = 16_000;

    #[test]
    fn trim_pending_drops_oldest_and_caps_len() {
        let mut v: Vec<i16> = (0..10).collect();
        trim_pending(&mut v, 4);
        assert_eq!(v, vec![6, 7, 8, 9]);
        trim_pending(&mut v, 4);
        assert_eq!(v.len(), 4);
        trim_pending(&mut v, 0);
        assert!(v.is_empty());
        assert_eq!(v.capacity(), 0);
    }

    #[test]
    fn reset_releases_utterance_capacity() {
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        // 長い声を入れて容量を伸ばす
        ep.push(&vec![3000i16; R as usize * 5]);
        let cap0 = ep.utt_capacity();
        assert!(cap0 >= R as usize, "cap {cap0}");
        ep.reset();
        assert!(!ep.in_speech());
        assert_eq!(ep.utt_capacity(), 0);
    }

    /// r162: `asr-eval` の録音は、届いた分をそのまま受け取る（話し始めの見張りは通さない）。止めている間は捨てる
    #[test]
    fn take_raw_hands_samples_without_endpointing() {
        let clip = AudioBuffer::new(R, vec![500; 1600]);
        let mut m = LiveMic::simulated(&[clip], 0, EndpointConfig::default()).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let got = m.take_raw();
        assert_eq!(got.len(), 1600);
        assert!(got.iter().all(|&s| s == 500));
        assert_eq!((m.received, m.peak), (1600, 500));
        assert!(!m.in_speech());
        let clip = AudioBuffer::new(R, vec![700; 1600]);
        let mut m = LiveMic::simulated(&[clip], 0, EndpointConfig::default()).unwrap();
        m.set_muted(true);
        std::thread::sleep(Duration::from_millis(150));
        assert!(m.take_raw().is_empty());
    }

    fn silence(ms: u64) -> Vec<i16> {
        // 小さな雑音（床）。決まった並びにして、テストを毎回同じにする
        (0..R as u64 * ms / 1000)
            .map(|i| if i % 2 == 0 { 30 } else { -30 })
            .collect()
    }

    fn tone(ms: u64) -> Vec<i16> {
        (0..R as u64 * ms / 1000)
            .map(|i| {
                ((i as f32 * 2.0 * std::f32::consts::PI * 220.0 / R as f32).sin() * 8000.0) as i16
            })
            .collect()
    }

    #[test]
    fn voiced_db_is_rms_of_voiced_frames() {
        // r46: 振幅 8000 の正弦波の RMS は 20·log10(8000/√2/32768) ≈ -15.3 dBFS。前後の床は入らない
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        let ev = run(&mut ep, &[silence(1000), tone(800), silence(1000)]);
        match &ev[1] {
            EndpointEvent::Utterance { voiced_db, .. } => {
                assert!((-15.8..=-14.8).contains(voiced_db), "{voiced_db}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(rms_dbfs(0.0, 0), -100.0);
    }

    #[test]
    fn voiced_db_so_far_only_while_in_speech() {
        // r54: 割り込みの判定に使う。話し始めの直後から声の強さが読める（話していないときは -100）
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        run(&mut ep, &[silence(1000)]);
        assert_eq!(ep.voiced_db_so_far(), -100.0);
        run(&mut ep, &[tone(300)]);
        assert!(ep.in_speech());
        let db = ep.voiced_db_so_far();
        assert!((-15.8..=-14.8).contains(&db), "{db}");
        run(&mut ep, &[silence(1000)]);
        assert_eq!(ep.voiced_db_so_far(), -100.0);
    }

    fn run(ep: &mut Endpointer, parts: &[Vec<i16>]) -> Vec<EndpointEvent> {
        let mut ev = Vec::new();
        for p in parts {
            // 届く大きさがまちまちでも同じになるよう、半端な大きさで渡す
            for c in p.chunks(333) {
                ev.extend(ep.push(c));
            }
        }
        ev
    }

    #[test]
    fn finds_one_utterance_with_preroll() {
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        let ev = run(&mut ep, &[silence(1000), tone(800), silence(1000)]);
        assert_eq!(ev.len(), 2, "{ev:?}");
        assert_eq!(ev[0], EndpointEvent::Started);
        match &ev[1] {
            EndpointEvent::Utterance {
                audio, voiced_ms, ..
            } => {
                assert!((760..=840).contains(voiced_ms), "{voiced_ms}");
                // 前置き 300 ms ＋ 声 800 ms ＋ 話し終えの待ち 700 ms の前後
                let d = audio.duration_ms();
                assert!((1700..=1900).contains(&d), "{d}");
            }
            other => panic!("{other:?}"),
        }
        assert!(!ep.in_speech());
    }

    #[test]
    fn short_noise_is_dropped_or_ignored() {
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        // 100 ms は話し始めに満たない
        let ev = run(&mut ep, &[silence(1000), tone(100), silence(1000)]);
        assert!(ev.is_empty(), "{ev:?}");
        // 200 ms は話し始めとみなすが、声の部分が 300 ms に満たないので捨てる
        let ev = run(&mut ep, &[tone(200), silence(1000)]);
        assert_eq!(ev.len(), 2, "{ev:?}");
        assert!(matches!(ev[1], EndpointEvent::Dropped { .. }));
    }

    #[test]
    fn short_pause_inside_speech_does_not_split() {
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        let ev = run(
            &mut ep,
            &[
                silence(1000),
                tone(500),
                silence(400),
                tone(500),
                silence(1000),
            ],
        );
        let utts: Vec<_> = ev
            .iter()
            .filter(|e| matches!(e, EndpointEvent::Utterance { .. }))
            .collect();
        assert_eq!(utts.len(), 1, "{ev:?}");
    }

    #[test]
    fn long_speech_is_cut_at_max() {
        let cfg = EndpointConfig {
            max_ms: 2_000,
            ..Default::default()
        };
        let mut ep = Endpointer::new(R, cfg);
        let ev = run(&mut ep, &[silence(1000), tone(5_000)]);
        let utts: Vec<_> = ev
            .iter()
            .filter(|e| matches!(e, EndpointEvent::Utterance { .. }))
            .collect();
        assert!(utts.len() >= 2, "{ev:?}");
    }

    #[test]
    fn reset_discards_partial_utterance() {
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        let ev = run(&mut ep, &[silence(1000), tone(500)]);
        assert_eq!(ev, vec![EndpointEvent::Started]);
        ep.reset();
        assert!(!ep.in_speech());
        let ev = run(&mut ep, &[silence(1000)]);
        assert!(ev.is_empty(), "{ev:?}");
    }

    #[test]
    fn simulated_mic_plays_in_real_time_and_pauses_while_muted() {
        let clip = AudioBuffer::new(R, tone(400));
        let mut m = LiveMic::simulated(
            &[clip],
            300,
            EndpointConfig {
                hang_ms: 200,
                ..Default::default()
            },
        )
        .unwrap();
        let mut ev = Vec::new();
        let t = Instant::now();
        while !m.exhausted() && t.elapsed().as_millis() < 3_000 {
            ev.extend(m.poll());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(m.exhausted());
        assert!(t.elapsed().as_millis() >= 900, "実際の時間で流れる");
        assert!(
            ev.iter()
                .any(|e| matches!(e, EndpointEvent::Utterance { .. })),
            "{ev:?}"
        );
        // 止めている間は流れず、戻すと止めた所から（止めていた間をまとめて流さない）
        let clip = AudioBuffer::new(R, tone(400));
        let mut m = LiveMic::simulated(&[clip], 300, EndpointConfig::default()).unwrap();
        m.set_muted(true);
        std::thread::sleep(std::time::Duration::from_millis(1_200));
        assert!(m.poll().is_empty());
        assert!(!m.exhausted());
        assert_eq!(m.received, 0);
        m.set_muted(false);
        std::thread::sleep(std::time::Duration::from_millis(100));
        m.poll();
        assert!(m.received < R as u64 / 2, "{}", m.received);
    }

    fn has_utt(ev: &[EndpointEvent]) -> bool {
        ev.iter()
            .any(|e| matches!(e, EndpointEvent::Utterance { .. }))
    }

    /// r77: 黙って early_ms で Pause、end_now で話し終え、話し直したら古い番号は効かない、extend_hang で延びる
    #[test]
    fn early_pause_end_now_and_extend() {
        let cfg = EndpointConfig {
            early_ms: 240,
            ..Default::default()
        };
        // 言い終えらしい: Pause のあと end_now で Utterance
        let mut ep = Endpointer::new(R, cfg);
        let ev = run(&mut ep, &[silence(400), tone(600), silence(300)]);
        let seq = ev
            .iter()
            .find_map(|e| match e {
                EndpointEvent::Pause { seq, audio, .. } => {
                    assert!(audio.samples().len() > R as usize / 2);
                    Some(*seq)
                }
                _ => None,
            })
            .expect("Pause");
        assert!(!has_utt(&ev));
        let u = ep.end_now(seq);
        assert!(matches!(u, Some(EndpointEvent::Utterance { .. })));
        assert!(!ep.in_speech());
        // 話し直したら古い番号では終えない・延ばせない
        let mut ep = Endpointer::new(R, cfg);
        let ev = run(&mut ep, &[silence(400), tone(600), silence(260)]);
        let old = ev
            .iter()
            .find_map(|e| match e {
                EndpointEvent::Pause { seq, .. } => Some(*seq),
                _ => None,
            })
            .unwrap();
        run(&mut ep, &[tone(200), silence(260)]);
        assert!(ep.end_now(old).is_none());
        assert!(!ep.extend_hang(old, 1_200));
        assert!(ep.in_speech());
        // 途中らしい: 1200 ms に延ばすと 700 ms では終わらない
        let mut ep = Endpointer::new(R, cfg);
        let ev = run(&mut ep, &[silence(400), tone(600), silence(260)]);
        let seq = ev
            .iter()
            .find_map(|e| match e {
                EndpointEvent::Pause { seq, .. } => Some(*seq),
                _ => None,
            })
            .unwrap();
        assert!(ep.extend_hang(seq, 1_200));
        let ev = run(&mut ep, &[silence(600)]);
        assert!(!has_utt(&ev));
        let ev = run(&mut ep, &[silence(400)]);
        assert!(has_utt(&ev));
        // 次の発話はもとの 700 ms
        let ev = run(&mut ep, &[silence(200), tone(600), silence(760)]);
        assert!(has_utt(&ev));
        // 0 なら Pause を出さない（今まで通り）
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        let ev = run(&mut ep, &[silence(400), tone(600), silence(800)]);
        assert!(!ev.iter().any(|e| matches!(e, EndpointEvent::Pause { .. })));
    }

    /// r77: WAV の後ろの間が hang より短くても、流し終えたら話し終えが来る
    #[test]
    fn simulated_mic_ends_utterance_when_exhausted() {
        let clip = AudioBuffer::new(R, tone(600));
        let mut m = LiveMic::simulated(&[clip], 50, EndpointConfig::default()).unwrap();
        let mut ev = Vec::new();
        let t = Instant::now();
        while !m.exhausted() && t.elapsed().as_millis() < 3_000 {
            ev.extend(m.poll());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        ev.extend(m.poll());
        assert!(m.exhausted());
        assert!(!m.in_speech());
        assert!(
            ev.iter()
                .any(|e| matches!(e, EndpointEvent::Utterance { .. })),
            "{ev:?}"
        );
    }

    /// r118: 長い話しかけの設定（区切り 15 秒・全体 45 秒）
    fn long_cfg() -> EndpointConfig {
        EndpointConfig {
            long_ms: 45_000,
            ..Default::default()
        }
    }

    /// r118: 知らせを短い形に（種類, 長さ ms, 区切りの数, 上限で切ったか）
    fn shape(ev: &[EndpointEvent]) -> Vec<(&'static str, u64, u32, bool)> {
        ev.iter()
            .map(|e| match e {
                EndpointEvent::Started => ("始め", 0, 0, false),
                EndpointEvent::Part { audio, n, .. } => ("区切り", audio.duration_ms(), *n, false),
                EndpointEvent::Utterance {
                    audio, joined, cut, ..
                } => (
                    "終え",
                    audio.duration_ms(),
                    joined.map(|j| j.parts).unwrap_or(0),
                    *cut,
                ),
                EndpointEvent::Pause { audio, .. } => ("間", audio.duration_ms(), 0, false),
                EndpointEvent::Dropped { .. } => ("捨て", 0, 0, false),
                EndpointEvent::Breath { talk_ms, .. } => ("息継ぎ", *talk_ms, 0, false),
            })
            .collect()
    }

    /// r118: フラグがオフなら今まで通り 15 秒で話し終えにする（続きは別の発話になる。live はここでマイクを止めるので捨てられる）
    #[test]
    fn long_off_cuts_at_15s_as_before() {
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        let ev = run(&mut ep, &[silence(1000), tone(20_000), silence(1000)]);
        let sh = shape(&ev);
        assert_eq!(sh[0].0, "始め");
        assert_eq!(sh[1].0, "終え");
        assert!((14_980..=15_020).contains(&sh[1].1), "{sh:?}");
        assert!(sh[1].3, "上限で切った印");
        assert!(matches!(
            ev[1],
            EndpointEvent::Utterance { joined: None, .. }
        ));
        // 続きは新しい話し始めから別の発話（区切りは出ない）
        assert!(!sh.iter().any(|x| x.0 == "区切り"), "{sh:?}");
        assert_eq!(sh.iter().filter(|x| x.0 == "終え").count(), 2, "{sh:?}");
        assert!(!sh.last().unwrap().3, "続きは黙って話し終え");
    }

    /// r118: オンなら 15 秒ごとの区切りを渡して聞き続け、話し終えで 1 つのターンになる（話し始めは 1 回）
    #[test]
    fn long_on_joins_parts_into_one_turn() {
        let mut ep = Endpointer::new(R, long_cfg());
        let ev = run(&mut ep, &[silence(1000), tone(40_000), silence(1000)]);
        let sh = shape(&ev);
        let kinds: Vec<_> = sh.iter().map(|x| x.0).collect();
        assert_eq!(kinds, ["始め", "区切り", "区切り", "終え"], "{sh:?}");
        assert!((14_980..=15_020).contains(&sh[1].1), "{sh:?}");
        assert!((14_980..=15_020).contains(&sh[2].1), "{sh:?}");
        match &ev[3] {
            EndpointEvent::Utterance {
                audio,
                voiced_ms,
                joined: Some(j),
                cut: false,
                ..
            } => {
                assert_eq!(j.parts, 2);
                assert!((29_960..=30_040).contains(&j.prior_ms), "{j:?}");
                // 声はターン全体で数える
                assert!((39_900..=40_100).contains(voiced_ms), "{voiced_ms}");
                // 最後の区切りは残り 10 秒 ＋ 話し終えの待ち
                let d = audio.duration_ms();
                assert!((10_500..=11_200).contains(&d), "{d}");
            }
            other => panic!("{other:?}"),
        }
        // 3 つの区切りの合計は、前置き＋声＋話し終えの待ち（取りこぼし・重なりなし）
        let total: u64 = sh.iter().filter(|x| x.0 != "始め").map(|x| x.1).sum();
        assert!((40_900..=41_100).contains(&total), "{total}");
        assert!(!ep.in_speech());
        // 次の話しかけは前の区切りを引き継がない
        let ev = run(&mut ep, &[tone(800), silence(1000)]);
        assert!(matches!(
            ev[1],
            EndpointEvent::Utterance {
                joined: None,
                cut: false,
                ..
            }
        ));
    }

    /// r118: 全体の上限（45 秒）で切ったら、そこで話し終え（上限の印つき）。区切りは 15 秒を超えない
    #[test]
    fn long_on_cuts_at_total_limit() {
        let mut ep = Endpointer::new(R, long_cfg());
        let ev = run(&mut ep, &[silence(1000), tone(60_000)]);
        let sh = shape(&ev);
        let kinds: Vec<_> = sh.iter().take(4).map(|x| x.0).collect();
        assert_eq!(kinds, ["始め", "区切り", "区切り", "終え"], "{sh:?}");
        assert!(sh[3].3, "上限で切った印 {sh:?}");
        match &ev[3] {
            EndpointEvent::Utterance {
                audio,
                joined: Some(j),
                ..
            } => {
                let all = j.prior_ms + audio.duration_ms();
                assert!((44_980..=45_020).contains(&all), "{all}");
            }
            other => panic!("{other:?}"),
        }
        assert!(sh.iter().all(|x| x.1 <= 15_020), "{sh:?}");
        // 上限のあとの声は新しい話し始め（live では上限で切った所でマイクを止めるので、ここは聞かない）
        assert_eq!(sh[4].0, "始め", "{sh:?}");
    }

    /// r118: 上限の少し前に短い間があれば、言葉の途中ではなくそこで区切る
    #[test]
    fn long_on_prefers_a_short_gap_for_the_cut() {
        let mut ep = Endpointer::new(R, long_cfg());
        let ev = run(
            &mut ep,
            &[
                silence(1000),
                tone(12_000),
                silence(300),
                tone(8_000),
                silence(1000),
            ],
        );
        let sh = shape(&ev);
        let kinds: Vec<_> = sh.iter().map(|x| x.0).collect();
        assert_eq!(kinds, ["始め", "区切り", "終え"], "{sh:?}");
        // 前置き 300 ＋ 声 12000 ＋ 間 300 の前後（間の終わりで切る。上限の 15 秒までは切らない）
        assert!((12_500..=12_700).contains(&sh[1].1), "{sh:?}");
        assert_eq!(sh[2].2, 1);
        // 切った後ろは次の区切りに残るので、合計は取りこぼさない
        let total: u64 = sh.iter().filter(|x| x.0 != "始め").map(|x| x.1).sum();
        assert!((21_200..=21_450).contains(&total), "{total}");
    }

    /// r118: 15 秒に届かない話しかけは、オンでもオフと同じ知らせが同じ所で出る（遅れが増えない）
    #[test]
    fn long_on_does_not_change_short_utterances() {
        fn at(cfg: EndpointConfig, parts: &[Vec<i16>]) -> Vec<(usize, String)> {
            let mut ep = Endpointer::new(R, cfg);
            let mut out = Vec::new();
            let mut i = 0;
            for p in parts {
                for c in p.chunks(333) {
                    for e in ep.push(c) {
                        out.push((i, format!("{:?}", shape(&[e]))));
                    }
                    i += 1;
                }
            }
            out
        }
        let cases: Vec<Vec<Vec<i16>>> = vec![
            vec![silence(1000), tone(800), silence(1000)],
            vec![
                silence(1000),
                tone(3_000),
                silence(400),
                tone(2_000),
                silence(1000),
            ],
            vec![silence(1000), tone(10_500), silence(1000)],
            vec![
                silence(1000),
                tone(12_000),
                silence(400),
                tone(1_500),
                silence(1000),
            ],
            vec![silence(1000), tone(200), silence(1000)],
        ];
        for early in [0, 250] {
            for c in &cases {
                let off = EndpointConfig {
                    early_ms: early,
                    ..Default::default()
                };
                let on = EndpointConfig {
                    early_ms: early,
                    ..long_cfg()
                };
                assert_eq!(at(off, c), at(on, c));
            }
        }
    }

    /// r118: 区切りのあとの下見（Pause）は、続きの印を持つ。区切りより前の下見の番号では話し終えにしない
    #[test]
    fn long_on_pause_after_part_is_marked_and_old_seq_is_stale() {
        let cfg = EndpointConfig {
            early_ms: 240,
            ..long_cfg()
        };
        let mut ep = Endpointer::new(R, cfg);
        let ev = run(&mut ep, &[silence(400), tone(10_000), silence(260)]);
        let old = ev
            .iter()
            .find_map(|e| match e {
                EndpointEvent::Pause { seq, joined, .. } => {
                    assert!(joined.is_none());
                    Some(*seq)
                }
                _ => None,
            })
            .unwrap();
        // 間の後に話し続けて、区切りが出る
        let ev = run(&mut ep, &[tone(6_000)]);
        assert!(ev
            .iter()
            .any(|e| matches!(e, EndpointEvent::Part { n: 1, .. })));
        assert!(ep.end_now(old).is_none());
        let ev = run(&mut ep, &[silence(260)]);
        let seq = ev
            .iter()
            .find_map(|e| match e {
                EndpointEvent::Pause { seq, joined, .. } => {
                    assert_eq!(joined.map(|j| j.parts), Some(1));
                    Some(*seq)
                }
                _ => None,
            })
            .expect("Pause");
        match ep.end_now(seq) {
            Some(EndpointEvent::Utterance {
                joined: Some(j),
                cut: false,
                ..
            }) => assert_eq!(j.parts, 1),
            other => panic!("{other:?}"),
        }
    }

    /// r118: 途中で捨てたら（マイクを止めた）、区切りの数も戻る
    #[test]
    fn long_on_reset_forgets_parts() {
        let mut ep = Endpointer::new(R, long_cfg());
        let ev = run(&mut ep, &[silence(1000), tone(16_000)]);
        assert!(ev.iter().any(|e| matches!(e, EndpointEvent::Part { .. })));
        ep.reset();
        let ev = run(&mut ep, &[silence(1000), tone(800), silence(1000)]);
        assert!(matches!(
            ev[1],
            EndpointEvent::Utterance { joined: None, .. }
        ));
    }

    fn bc_cfg() -> EndpointConfig {
        EndpointConfig {
            breath_ms: 400,
            ..EndpointConfig::default()
        }
    }

    /// r135: 走らせ方と同じく、届いた分を見たあとで `Breath` があれば `hold_ms` だけ数えないでおく
    /// （言うのは、この呼び出しの中の最初の息継ぎだけ。2 度目からは間隔で言わない形）
    fn feed_bc(ep: &mut Endpointer, parts: &[Vec<i16>], hold_ms: u64) -> Vec<EndpointEvent> {
        let mut ev = Vec::new();
        for p in parts {
            for c in p.chunks(333) {
                let got = ep.push(c);
                let said = ev.iter().any(|e| matches!(e, EndpointEvent::Breath { .. }));
                if !said
                    && got
                        .iter()
                        .any(|e| matches!(e, EndpointEvent::Breath { .. }))
                {
                    ep.hold(hold_ms);
                }
                ev.extend(got);
            }
        }
        ev
    }

    fn count(ev: &[EndpointEvent], f: fn(&EndpointEvent) -> bool) -> usize {
        ev.iter().filter(|e| f(e)).count()
    }

    #[test]
    fn r135_breath_after_a_short_pause_in_long_talk() {
        let mut ep = Endpointer::new(R, bc_cfg());
        let ev = run(&mut ep, &[silence(1000), tone(5000), silence(450)]);
        let b: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                EndpointEvent::Breath { turn, talk_ms } => Some((*turn, *talk_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(b.len(), 1, "{ev:?}");
        assert_eq!(b[0].0, 1);
        assert!((4_900..=5_100).contains(&b[0].1), "{b:?}");
        // 話し終えはいつも通り（息継ぎを知らせても区切らない）
        let ev = run(&mut ep, &[silence(1000)]);
        assert_eq!(
            count(&ev, |e| matches!(e, EndpointEvent::Utterance { .. })),
            1
        );
        assert_eq!(count(&ev, |e| matches!(e, EndpointEvent::Breath { .. })), 0);
    }

    #[test]
    fn r135_breath_off_or_not_shorter_than_hang() {
        // 0 なら知らせない（--no-backchannel）
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        let ev = run(&mut ep, &[silence(1000), tone(5000), silence(1000)]);
        assert_eq!(count(&ev, |e| matches!(e, EndpointEvent::Breath { .. })), 0);
        // 話し終えの黙りより短くなければ知らせない
        let mut ep = Endpointer::new(
            R,
            EndpointConfig {
                breath_ms: 700,
                ..EndpointConfig::default()
            },
        );
        let ev = run(&mut ep, &[silence(1000), tone(5000), silence(1000)]);
        assert_eq!(count(&ev, |e| matches!(e, EndpointEvent::Breath { .. })), 0);
    }

    #[test]
    fn r135_hold_keeps_one_turn_when_user_talks_over_the_backchannel() {
        // 息継ぎで「うん」（600 ms 数えない）。その間に強い音（回り込み・相手の声）があり、相手はそのまま話し続ける
        let mut ep = Endpointer::new(R, bc_cfg());
        let ev = feed_bc(
            &mut ep,
            &[
                silence(1000),
                tone(5000),
                silence(400),
                tone(600),
                tone(2000),
                silence(1000),
            ],
            600,
        );
        assert_eq!(count(&ev, |e| *e == EndpointEvent::Started), 1, "{ev:?}");
        assert_eq!(
            count(&ev, |e| matches!(e, EndpointEvent::Dropped { .. })),
            0
        );
        let utts: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                EndpointEvent::Utterance {
                    audio, voiced_ms, ..
                } => Some((audio.duration_ms(), *voiced_ms)),
                _ => None,
            })
            .collect();
        assert_eq!(utts.len(), 1, "{ev:?}");
        // 前置き 300 + 5000 + 400 + 600 + 2000 + 話し終えの待ち 700（音は捨てない）
        assert!((8_900..=9_100).contains(&utts[0].0), "{utts:?}");
        // 鳴らしている間の声は数えない（7000 ms のうち、数えない 600 ms を除く）
        assert!((6_900..=7_100).contains(&utts[0].1), "{utts:?}");
    }

    #[test]
    fn r135_breath_keeps_the_turn_number_across_long_parts() {
        // 長い話しかけ（区切りをまたぐ）でも同じターンの番号で、話した長さは前の区切りから数える
        let mut ep = Endpointer::new(
            R,
            EndpointConfig {
                breath_ms: 400,
                ..long_cfg()
            },
        );
        let ev = feed_bc(
            &mut ep,
            &[
                silence(1000),
                tone(16_000),
                silence(400),
                tone(2000),
                silence(1500),
            ],
            500,
        );
        let s = shape(&ev);
        assert_eq!(s.iter().filter(|x| x.0 == "区切り").count(), 1, "{s:?}");
        assert_eq!(s.iter().filter(|x| x.0 == "終え").count(), 1, "{s:?}");
        let b: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                EndpointEvent::Breath { turn, talk_ms } => Some((*turn, *talk_ms)),
                _ => None,
            })
            .collect();
        // 区切りの後の息継ぎと、話し終える前の息継ぎ（言うかは段の値で決める）。どちらも同じターン
        assert_eq!(b.len(), 2, "{s:?}");
        assert!(b.iter().all(|x| x.0 == 1));
        assert!((15_900..=16_100).contains(&b[0].1), "{b:?}");
        assert!((18_300..=18_500).contains(&b[1].1), "{b:?}");
    }

    #[test]
    fn r135_hold_does_not_end_or_split_the_turn() {
        // 息継ぎ 400 ms ＋ 数えない 600 ms は話し終えの 700 ms を超えるが、その間に話し終えにしない
        let mut ep = Endpointer::new(R, bc_cfg());
        let ev = feed_bc(&mut ep, &[silence(1000), tone(5000), silence(400)], 600);
        assert!(ep.holding());
        let ev2 = feed_bc(&mut ep, &[silence(600)], 600);
        assert!(ev2.is_empty(), "{ev2:?}");
        assert!(ep.in_speech() && !ep.holding());
        // 明けたら残りの 300 ms で話し終え（1 つのターン）
        let ev3 = feed_bc(&mut ep, &[silence(320)], 600);
        assert_eq!(
            count(&ev3, |e| matches!(e, EndpointEvent::Utterance { .. })),
            1,
            "{ev:?} {ev3:?}"
        );
    }

    #[test]
    fn r135_echo_after_the_user_stopped_is_weakened_and_starts_nothing() {
        // 相手は息継ぎで話し終えていた。「うん」の回り込み（強い音 400 ms）は声に数えず、話し終えは延びるが 1 つのまま
        let mut ep = Endpointer::new(R, bc_cfg());
        let ev = feed_bc(
            &mut ep,
            &[silence(1000), tone(5000), silence(400), tone(400)],
            600,
        );
        let ev2 = feed_bc(&mut ep, &[silence(200), silence(1500)], 600);
        let all: Vec<_> = ev.into_iter().chain(ev2).collect();
        assert_eq!(count(&all, |e| *e == EndpointEvent::Started), 1, "{all:?}");
        let u: Vec<_> = all
            .iter()
            .filter_map(|e| match e {
                EndpointEvent::Utterance { audio, .. } => Some(audio),
                _ => None,
            })
            .collect();
        assert_eq!(u.len(), 1);
        // 鳴らしている間の音は弱めて残した（前置き 320 + 5000 + 400 の後ろの 400 ms）
        let s = u[0].samples();
        let at = (R as usize) * 5_720 / 1000;
        let peak = s[at..at + R as usize * 400 / 1000]
            .iter()
            .map(|x| x.saturating_abs())
            .max()
            .unwrap();
        assert!(
            peak > 0 && peak <= (8000.0 * HOLD_GAIN) as i16 + 1,
            "{peak}"
        );
        // 話していない間の hold でも、話し始めにしない
        let mut ep = Endpointer::new(R, bc_cfg());
        run(&mut ep, &[silence(1000)]);
        ep.hold(600);
        let ev = run(&mut ep, &[tone(560), silence(1000)]);
        assert!(ev.is_empty(), "{ev:?}");
        ep.reset();
        assert!(!ep.holding());
    }

    #[test]
    fn floor_follows_louder_room() {
        let mut ep = Endpointer::new(R, EndpointConfig::default());
        run(&mut ep, &[silence(1000)]);
        let quiet = ep.floor_db();
        // 少し大きい部屋の音（床から 6 dB 上。声とはみなさない）が続くと、床がゆっくり上がる
        let room: Vec<i16> = silence(3000).iter().map(|s| s * 2).collect();
        let ev = run(&mut ep, &[room]);
        assert!(ev.is_empty(), "{ev:?}");
        assert!(ep.floor_db() > quiet + 3.0, "{} {}", quiet, ep.floor_db());
    }

    /// 割り込みは無し（2026-11-04 00:37 JST の指示）: 止めている間（話している間）に届いた大きな音は、
    /// 話し始めにならず、戻した後にも続きとして聞かない。本物のマイクと同じく、届いた分を直に置いて確かめる
    #[test]
    fn no_barge_in_while_muted() {
        let mut m = LiveMic::simulated(
            &[AudioBuffer::new(R, silence(100))],
            0,
            EndpointConfig::default(),
        )
        .unwrap();
        // 床を作る
        m.pending.lock().unwrap().extend_from_slice(&silence(1000));
        assert!(m.poll().is_empty());
        m.set_muted(true);
        // 話している間に話しかけられた（大きな声が 1 秒）
        for c in tone(1000).chunks(320) {
            m.pending.lock().unwrap().extend_from_slice(c);
            assert!(m.poll().is_empty(), "止めている間は話し始めにしない");
        }
        assert!(!m.in_speech());
        // 声の途中で戻しても、止めていた間の分は捨ててあり、続きとして話し終えにしない
        m.pending.lock().unwrap().extend_from_slice(&tone(200));
        m.set_muted(false);
        assert!(m.pending.lock().unwrap().is_empty());
        let mut ev = Vec::new();
        m.pending.lock().unwrap().extend_from_slice(&silence(1500));
        ev.extend(m.poll());
        assert!(
            !ev.iter()
                .any(|e| matches!(e, EndpointEvent::Utterance { .. } | EndpointEvent::Started)),
            "{ev:?}"
        );
    }
    #[test]
    fn next_mic_backoff_is_1_2_5_then_capped_at_15() {
        assert_eq!(next_mic_backoff(Duration::ZERO), Duration::from_secs(1));
        assert_eq!(
            next_mic_backoff(Duration::from_millis(500)),
            Duration::from_secs(1)
        );
        assert_eq!(
            next_mic_backoff(Duration::from_secs(1)),
            Duration::from_secs(2)
        );
        assert_eq!(
            next_mic_backoff(Duration::from_secs(2)),
            Duration::from_secs(5)
        );
        assert_eq!(
            next_mic_backoff(Duration::from_secs(5)),
            Duration::from_secs(15)
        );
        assert_eq!(
            next_mic_backoff(Duration::from_secs(15)),
            Duration::from_secs(15)
        );
        assert_eq!(
            next_mic_backoff(Duration::from_secs(30)),
            Duration::from_secs(15)
        );
    }

    #[test]
    fn mic_stalled_uses_open_time_until_a_callback_arrives() {
        let t0 = Instant::now();
        let stall = Duration::from_secs(5);
        assert!(
            !mic_stalled(None, t0, t0 + Duration::from_secs(4), stall),
            "開けてから 4 秒ではまだ止めない"
        );
        assert!(
            mic_stalled(None, t0, t0 + Duration::from_secs(5), stall),
            "コールバックが一度も来ず 5 秒たったら止まったとみなす"
        );
        let cb = t0 + Duration::from_secs(3);
        assert!(
            !mic_stalled(Some(cb), t0, t0 + Duration::from_secs(7), stall),
            "3 秒に来たあとの 4 秒では止めない"
        );
        assert!(
            mic_stalled(Some(cb), t0, t0 + Duration::from_secs(8), stall),
            "最後のコールバックから 5 秒で止まったとみなす"
        );
    }

    #[test]
    fn maintain_does_not_reopen_a_simulated_mic() {
        let clip = AudioBuffer::new(16_000, vec![0; 1600]);
        let mut m = LiveMic::simulated(&[clip], 50, EndpointConfig::default()).unwrap();
        m.force_stall_from(Instant::now() - Duration::from_secs(30));
        assert!(m.maintain().is_empty(), "WAV の入力は開き直さない");
        assert_eq!(m.reopen_count(), 0);
    }
}
