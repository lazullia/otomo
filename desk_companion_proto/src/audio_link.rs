//! companion と discord-bridge の間で音を運ぶ枠。ここはバイト列の組み立てと読みだけで、ソケットは使う側が持つ。
//!
//! 1 枠 = 種類 1 バイト + 中身の長さ（u32 LE）+ 中身。
//! 音（`Audio`）の中身は 標本化周波数（u32 LE）+ モノラル i16 LE の並び。
//!
//! 向き:
//! - bridge → companion: `Hello`（つないだ直後）・`Join`（通話に入った）・`Leave`・`Company`（通話にオーナーのほかの人がいるか。`Join` のあとと、変わったとき）・`Audio`（オーナーの声だけ。20 ms ずつ、黙っている間は 0 の並び）
//! - companion → bridge: `Audio`（相棒の声）・`End`（1 回の返事の声がここまで）・`Stop`（割り込まれたので、まだ鳴らしていない分を捨てる）
//! - チャット（通話の外でも使う）: bridge → companion が `ChatIn`（オーナーが書いた文）、companion → bridge が `ChatOut`（相棒の返事の文）。中身は UTF-8
//!
//! 音声はメモリの中だけ（DC-ADR-3）。読み終えたバイトは 0 で埋めてから捨てる。

/// 枠の形の版。合わない相手とは話さない。
pub const VERSION: u16 = 3;
/// 中身の上限。壊れた長さで大きく確保しないため（20 ms の声はずっと小さい）。
pub const MAX_PAYLOAD: usize = 1 << 20;

const K_HELLO: u8 = 1;
const K_JOIN: u8 = 2;
const K_LEAVE: u8 = 3;
const K_AUDIO: u8 = 4;
const K_END: u8 = 5;
const K_STOP: u8 = 6;
const K_COMPANY: u8 = 7;
const K_CHAT_IN: u8 = 8;
const K_CHAT_OUT: u8 = 9;
/// チャットの文の上限（バイト）。Discord の 1 通は 2000 字まで
pub const MAX_CHAT: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Hello { version: u16 },
    Join,
    Leave,
    /// 通話にオーナーのほかの人がいる（true）か、いない（false）か。いる間、companion は呼びかけを要る
    Company(bool),
    /// オーナーがチャットに書いた文
    ChatIn(String),
    /// 相棒のチャットの返事
    ChatOut(String),
    Audio { rate: u32, samples: Vec<i16> },
    End,
    Stop,
}

impl Frame {
    /// 記録用の短い名前（中身は出さない）。
    pub fn name(&self) -> &'static str {
        match self {
            Frame::Hello { .. } => "hello",
            Frame::Join => "join",
            Frame::Leave => "leave",
            Frame::Company(_) => "company",
            Frame::ChatIn(_) => "chat-in",
            Frame::ChatOut(_) => "chat-out",
            Frame::Audio { .. } => "audio",
            Frame::End => "end",
            Frame::Stop => "stop",
        }
    }
}

fn head(kind: u8, len: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(5 + len);
    v.push(kind);
    v.extend_from_slice(&(len as u32).to_le_bytes());
    v
}

/// 1 枠をバイト列にする。
pub fn encode(f: &Frame) -> Vec<u8> {
    match f {
        Frame::Hello { version } => {
            let mut v = head(K_HELLO, 2);
            v.extend_from_slice(&version.to_le_bytes());
            v
        }
        Frame::Join => head(K_JOIN, 0),
        Frame::Leave => head(K_LEAVE, 0),
        Frame::Company(on) => {
            let mut v = head(K_COMPANY, 1);
            v.push(*on as u8);
            v
        }
        Frame::ChatIn(t) | Frame::ChatOut(t) => {
            let k = if matches!(f, Frame::ChatIn(_)) { K_CHAT_IN } else { K_CHAT_OUT };
            // 長すぎる文は字の切れ目で詰める（壊れた UTF-8 を送らない）
            let mut end = t.len().min(MAX_CHAT);
            while !t.is_char_boundary(end) {
                end -= 1;
            }
            let mut v = head(k, end);
            v.extend_from_slice(&t.as_bytes()[..end]);
            v
        }
        Frame::End => head(K_END, 0),
        Frame::Stop => head(K_STOP, 0),
        Frame::Audio { rate, samples } => {
            let mut v = head(K_AUDIO, 4 + samples.len() * 2);
            v.extend_from_slice(&rate.to_le_bytes());
            for s in samples {
                v.extend_from_slice(&s.to_le_bytes());
            }
            v
        }
    }
}

/// 届いたバイトを溜め、揃った枠から順に返す。
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// 次の枠。まだ揃っていなければ `Ok(None)`。壊れていれば `Err`（その後は使わず、つなぎ直す）。
    pub fn next_frame(&mut self) -> Result<Option<Frame>, String> {
        if self.buf.len() < 5 {
            return Ok(None);
        }
        let kind = self.buf[0];
        let len = u32::from_le_bytes([self.buf[1], self.buf[2], self.buf[3], self.buf[4]]) as usize;
        if len > MAX_PAYLOAD {
            return Err(format!("中身が長すぎる（{len} バイト）"));
        }
        if self.buf.len() < 5 + len {
            return Ok(None);
        }
        let body = &self.buf[5..5 + len];
        let f = match kind {
            K_HELLO if len == 2 => Frame::Hello {
                version: u16::from_le_bytes([body[0], body[1]]),
            },
            K_JOIN if len == 0 => Frame::Join,
            K_LEAVE if len == 0 => Frame::Leave,
            K_COMPANY if len == 1 && body[0] <= 1 => Frame::Company(body[0] == 1),
            K_CHAT_IN | K_CHAT_OUT if len <= MAX_CHAT => {
                let t = std::str::from_utf8(body).map_err(|_| "チャットの文が UTF-8 でない".to_string())?.to_string();
                if kind == K_CHAT_IN {
                    Frame::ChatIn(t)
                } else {
                    Frame::ChatOut(t)
                }
            }
            K_END if len == 0 => Frame::End,
            K_STOP if len == 0 => Frame::Stop,
            K_AUDIO if len >= 4 && len % 2 == 0 => {
                let rate = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
                if rate == 0 {
                    return Err("標本化周波数が 0".into());
                }
                let samples = body[4..]
                    .chunks_exact(2)
                    .map(|c| i16::from_le_bytes([c[0], c[1]]))
                    .collect();
                Frame::Audio { rate, samples }
            }
            _ => return Err(format!("知らない枠（種類 {kind}・長さ {len}）")),
        };
        self.buf[..5 + len].fill(0);
        self.buf.drain(..5 + len);
        Ok(Some(f))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.buf.fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_frame_round_trips_even_when_split_byte_by_byte() {
        let frames = vec![
            Frame::Hello { version: VERSION },
            Frame::Join,
            Frame::Company(true),
            Frame::Company(false),
            Frame::ChatIn("ルナ、今日の予定は？".into()),
            Frame::ChatOut(String::new()),
            Frame::Audio { rate: 16000, samples: vec![0, 1, -1, i16::MAX, i16::MIN] },
            Frame::Audio { rate: 24000, samples: vec![] },
            Frame::End,
            Frame::Stop,
            Frame::Leave,
        ];
        let bytes: Vec<u8> = frames.iter().flat_map(encode).collect();
        let mut d = Decoder::new();
        let mut got = Vec::new();
        for b in bytes {
            d.push(&[b]);
            while let Some(f) = d.next_frame().unwrap() {
                got.push(f);
            }
        }
        assert_eq!(got, frames);
        assert!(d.buf.is_empty());
    }

    #[test]
    fn broken_frames_are_errors() {
        let mut d = Decoder::new();
        d.push(&[200, 0, 0, 0, 0]);
        assert!(d.next_frame().is_err(), "知らない種類");
        let mut d = Decoder::new();
        d.push(&[K_AUDIO, 0xff, 0xff, 0xff, 0x7f]);
        assert!(d.next_frame().is_err(), "長さの上限");
        let mut d = Decoder::new();
        d.push(&[K_AUDIO, 3, 0, 0, 0, 1, 2, 3]);
        assert!(d.next_frame().is_err(), "標本化周波数に足りない");
        let mut d = Decoder::new();
        d.push(&encode(&Frame::Audio { rate: 0, samples: vec![1] }));
        assert!(d.next_frame().is_err(), "周波数 0");
        let mut d = Decoder::new();
        d.push(&[K_JOIN, 1, 0, 0, 0, 7]);
        assert!(d.next_frame().is_err(), "中身の無い枠に中身");
        let mut d = Decoder::new();
        d.push(&[K_COMPANY, 1, 0, 0, 0, 2]);
        assert!(d.next_frame().is_err(), "いる・いないは 0 か 1");
        let mut d = Decoder::new();
        d.push(&[K_CHAT_IN, 1, 0, 0, 0, 0xff]);
        assert!(d.next_frame().is_err(), "壊れた UTF-8");
    }

    #[test]
    fn long_chat_is_cut_at_a_char_boundary() {
        let long = "あ".repeat(MAX_CHAT); // 3 バイトずつ
        let mut d = Decoder::new();
        d.push(&encode(&Frame::ChatOut(long)));
        let Some(Frame::ChatOut(t)) = d.next_frame().unwrap() else { panic!() };
        assert_eq!(t.len(), MAX_CHAT / 3 * 3);
    }

    #[test]
    fn partial_frame_waits() {
        let b = encode(&Frame::Audio { rate: 16000, samples: vec![5; 320] });
        let mut d = Decoder::new();
        d.push(&b[..100]);
        assert_eq!(d.next_frame().unwrap(), None);
        d.push(&b[100..]);
        assert!(matches!(d.next_frame().unwrap(), Some(Frame::Audio { rate: 16000, .. })));
    }
}
