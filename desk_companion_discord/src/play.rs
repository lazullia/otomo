//! companion から届いた相棒の声を、songbird の読み口（`RawAdapter` に渡す、f32 LE の並び）にする。
//!
//! 1 回の返事 = 1 つの `Utterance`。声はあとから少しずつ届くので、まだ届いていない間は 20 ms の無音を返して
//! 曲を終わらせない（読み口が 0 を返すと songbird は曲の終わりとみなす）。`End` のあと残りを読み切ったら終わる。
//! 割り込まれたら（`Stop`）、まだ鳴らしていない分を 0 で埋めて捨て、すぐ終わる。
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Inner {
    q: VecDeque<f32>,
    ended: bool,
    stopped: bool,
}

#[derive(Default)]
pub struct Utterance {
    inner: Mutex<Inner>,
}

impl Utterance {
    pub fn push(&self, samples: &[i16]) {
        let mut g = self.inner.lock().unwrap();
        if g.ended || g.stopped {
            return;
        }
        g.q.extend(samples.iter().map(|&s| s as f32 / 32768.0));
    }

    pub fn end(&self) {
        self.inner.lock().unwrap().ended = true;
    }

    pub fn stop(&self) {
        let mut g = self.inner.lock().unwrap();
        g.q.iter_mut().for_each(|s| *s = 0.0);
        g.q.clear();
        g.stopped = true;
        g.ended = true;
    }

    /// 読み切って終わった（もう鳴らすものが無い）。
    pub fn finished(&self) -> bool {
        let g = self.inner.lock().unwrap();
        g.ended && g.q.is_empty()
    }
}

/// songbird に渡す読み口。1 回の読みで渡すのは 20 ms まで（先読みで無音が溜まり、声が遅れないため）。
pub struct Reader {
    u: Arc<Utterance>,
    chunk: usize,
    pending: Vec<u8>,
}

impl Reader {
    pub fn new(u: Arc<Utterance>, rate: u32) -> Self {
        Self { u, chunk: (rate / 50).max(1) as usize, pending: Vec::new() }
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.pending.is_empty() {
            let mut g = self.u.inner.lock().unwrap();
            if g.stopped {
                return Ok(0);
            }
            let n = g.q.len().min(self.chunk);
            if n > 0 {
                for s in g.q.drain(..n) {
                    self.pending.extend_from_slice(&s.to_le_bytes());
                }
            } else if g.ended {
                return Ok(0);
            } else {
                self.pending.resize(self.chunk * 4, 0);
            }
        }
        let n = buf.len().min(self.pending.len());
        buf[..n].copy_from_slice(&self.pending[..n]);
        self.pending[..n].fill(0);
        self.pending.drain(..n);
        Ok(n)
    }
}

impl Seek for Reader {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

impl symphonia_core::io::MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        false
    }
    fn byte_len(&self) -> Option<u64> {
        None
    }
}

/// 届いた枠から、いつ新しい曲を始めるかを決める。
#[derive(Default)]
pub struct Player {
    cur: Option<(Arc<Utterance>, u32)>,
    live: Vec<Arc<Utterance>>,
}

impl Player {
    /// 声を足す。新しい曲を始めるべきなら、その `Utterance` と周波数を返す（周波数が変わったら別の曲にする）。
    pub fn audio(&mut self, rate: u32, samples: &[i16]) -> Option<(Arc<Utterance>, u32)> {
        self.live.retain(|u| !u.finished());
        if let Some((u, r)) = &self.cur {
            if *r == rate {
                u.push(samples);
                return None;
            }
            u.end();
        }
        let u = Arc::new(Utterance::default());
        u.push(samples);
        self.cur = Some((u.clone(), rate));
        self.live.push(u.clone());
        Some((u, rate))
    }

    pub fn end(&mut self) {
        if let Some((u, _)) = self.cur.take() {
            u.end();
        }
    }

    /// まだ鳴っている曲も含めて、全部止める。
    pub fn stop(&mut self) {
        self.cur = None;
        for u in self.live.drain(..) {
            u.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all_f32(r: &mut Reader, max_reads: usize) -> (Vec<f32>, bool) {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        for _ in 0..max_reads {
            let n = r.read(&mut buf).unwrap();
            if n == 0 {
                return (out, true);
            }
            out.extend(buf[..n].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
        }
        (out, false)
    }

    #[test]
    fn plays_samples_then_silence_until_end_then_finishes() {
        let mut p = Player::default();
        let (u, rate) = p.audio(1000, &[16384; 30]).unwrap();
        let mut r = Reader::new(u.clone(), rate);
        let (got, eof) = read_all_f32(&mut r, 3);
        assert!(!eof);
        assert_eq!(got.len(), 50, "1 回に 20 ms（1000 Hz なら 20 標本）まで: 20 + 10 + 無音 20");
        assert_eq!(&got[..30], &[0.5; 30]);
        assert_eq!(&got[30..], &[0.0; 20], "届いていない間は無音");
        assert!(p.audio(1000, &[0; 5]).is_none(), "同じ返事の続き");
        p.end();
        let (got, eof) = read_all_f32(&mut r, 5);
        assert_eq!(got.len(), 5);
        assert!(eof && u.finished());
    }

    #[test]
    fn stop_ends_every_live_utterance_at_once() {
        let mut p = Player::default();
        let (a, _) = p.audio(1000, &[1; 100]).unwrap();
        p.end();
        let (b, _) = p.audio(1000, &[1; 100]).unwrap();
        p.stop();
        for u in [a, b] {
            let mut r = Reader::new(u, 1000);
            assert_eq!(r.read(&mut [0u8; 64]).unwrap(), 0);
        }
    }

    #[test]
    fn a_new_rate_starts_a_new_track_and_ends_the_old() {
        let mut p = Player::default();
        let (a, _) = p.audio(1000, &[1; 3]).unwrap();
        let (_b, r) = p.audio(2000, &[1; 3]).unwrap();
        assert_eq!(r, 2000);
        let mut ra = Reader::new(a.clone(), 1000);
        let (got, eof) = read_all_f32(&mut ra, 3);
        assert_eq!(got.len(), 3);
        assert!(eof);
    }

    #[test]
    fn small_buffers_get_whole_samples_over_several_reads() {
        let u = Arc::new(Utterance::default());
        u.push(&[16384, -16384]);
        u.end();
        let mut r = Reader::new(u, 1000);
        let mut bytes = Vec::new();
        let mut b = [0u8; 3];
        loop {
            let n = r.read(&mut b).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&b[..n]);
        }
        assert_eq!(bytes.len(), 8);
        assert_eq!(f32::from_le_bytes(bytes[4..8].try_into().unwrap()), -0.5);
    }

    #[tokio::test]
    async fn songbird_can_open_the_raw_stream() {
        // songbird が RawAdapter の f32 PCM を読めること（PCM デコーダが組み込まれていないと
        // 「no compatible track found」で 1 音も流れない）
        use songbird::input::{codecs, Input, RawAdapter};
        let u = Arc::new(Utterance::default());
        u.push(&[16384; 320]);
        u.end();
        let input: Input = RawAdapter::new(Reader::new(u, 16000), 16000, 1).into();
        let r = input.make_playable_async(codecs::get_codec_registry(), codecs::get_probe()).await;
        assert!(r.is_ok(), "songbird が声を読めない: {:?}", r.err());
    }
}
