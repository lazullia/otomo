//! r36: `ws://` の WebSocket クライアント（RFC 6455 の必要な所だけ、std だけ）。
//!
//! - クライアントから送るフレームは必ずマスクする（キーは時刻と回数から作る擬似乱数。暗号の強さは要らない）
//! - 受け取り: テキスト・続き（断片化）・ping（pong を返す）・pong・close。制御フレームは断片の途中にも来てよい
//! - `Sec-WebSocket-Accept` の検証は省いた（SHA-1 を自分で書かないため）。101 の応答と `Upgrade: websocket` だけを見る。
//!   つなぐ先は自分で設定した HA（LAN・同じ機械）だけを想定している
//! - `wss://`（TLS）は扱わない（std に TLS が無い）。HA を LAN の `ws://` で使う前提
use std::io::{self, Read, Write};

pub const OP_CONT: u8 = 0x0;
pub const OP_TEXT: u8 = 0x1;
pub const OP_BIN: u8 = 0x2;
pub const OP_CLOSE: u8 = 0x8;
pub const OP_PING: u8 = 0x9;
pub const OP_PONG: u8 = 0xA;

/// 受け取るメッセージの上限（HA の get_states は大きくなりうる）
pub const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// `ws://host:port/path` を分ける。
pub fn parse_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| "URL は ws:// で始めてください（wss:// は扱わない）".to_string())?;
    let (hp, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match hp.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>()
                .map_err(|_| format!("ポートが読めない: {p}"))?,
        ),
        None => (hp.to_string(), 80),
    };
    if host.is_empty() {
        return Err("URL にホストが無い".into());
    }
    Ok((host, port, path))
}

/// 擬似乱数（xorshift）。マスクのキーと Sec-WebSocket-Key に使う。
pub struct Rng(u64);
impl Rng {
    pub fn new() -> Self {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        Self((t ^ 0x9E37_79B9_7F4A_7C15 ^ ((std::process::id() as u64) << 32)) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}
impl Default for Rng {
    fn default() -> Self {
        Self::new()
    }
}

pub fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = ((c[0] as u32) << 16)
            | ((*c.get(1).unwrap_or(&0) as u32) << 8)
            | (*c.get(2).unwrap_or(&0) as u32);
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// 握手の頼み（HTTP/1.1 の Upgrade）。
pub fn handshake_request(host: &str, port: u16, path: &str, key: &str) -> String {
    format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )
}

/// 握手の応答（ヘッダの終わりまで）を確かめる。101 と Upgrade: websocket だけを見る（Accept の検証は省く）。
pub fn check_handshake(resp: &str) -> Result<(), String> {
    let first = resp.lines().next().unwrap_or("");
    if !first.starts_with("HTTP/1.1 101") {
        return Err(format!(
            "握手の応答が 101 でない: {}",
            first.chars().take(40).collect::<String>()
        ));
    }
    let up = resp.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("upgrade:") && l.contains("websocket")
    });
    if !up {
        return Err("握手の応答に Upgrade: websocket が無い".into());
    }
    Ok(())
}

/// クライアントのフレーム（FIN=1、マスクあり）を作る。
pub fn encode_frame(op: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut f = vec![0x80 | (op & 0x0F)];
    let n = payload.len();
    if n < 126 {
        f.push(0x80 | n as u8);
    } else if n <= 0xFFFF {
        f.push(0x80 | 126);
        f.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        f.push(0x80 | 127);
        f.extend_from_slice(&(n as u64).to_be_bytes());
    }
    f.extend_from_slice(&mask);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    f
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub fin: bool,
    pub op: u8,
    pub payload: Vec<u8>,
}

/// バッファの頭から 1 フレームを読む。足りなければ Ok(None)。戻り値は（フレーム、使った長さ）。
pub fn decode_frame(buf: &[u8]) -> Result<Option<(Frame, usize)>, String> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let fin = buf[0] & 0x80 != 0;
    if buf[0] & 0x70 != 0 {
        return Err("RSV ビットが立っている（拡張は使わない）".into());
    }
    let op = buf[0] & 0x0F;
    let masked = buf[1] & 0x80 != 0;
    let mut n = (buf[1] & 0x7F) as usize;
    let mut i = 2;
    if n == 126 {
        if buf.len() < 4 {
            return Ok(None);
        }
        n = u16::from_be_bytes([buf[2], buf[3]]) as usize;
        i = 4;
    } else if n == 127 {
        if buf.len() < 10 {
            return Ok(None);
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&buf[2..10]);
        let v = u64::from_be_bytes(b);
        if v > MAX_MESSAGE as u64 {
            return Err("フレームが大きすぎる".into());
        }
        n = v as usize;
        i = 10;
    }
    if n > MAX_MESSAGE {
        return Err("フレームが大きすぎる".into());
    }
    let mut key = [0u8; 4];
    if masked {
        if buf.len() < i + 4 {
            return Ok(None);
        }
        key.copy_from_slice(&buf[i..i + 4]);
        i += 4;
    }
    if buf.len() < i + n {
        return Ok(None);
    }
    let mut payload = buf[i..i + n].to_vec();
    if masked {
        for (j, b) in payload.iter_mut().enumerate() {
            *b ^= key[j % 4];
        }
    }
    if op >= 0x8 && (!fin || n > 125) {
        return Err("制御フレームが断片化されているか長すぎる".into());
    }
    Ok(Some((Frame { fin, op, payload }, i + n)))
}

/// 受け取ったものを組み立てた結果。
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Text(String),
    /// ping を受けた（中身。pong で返す）
    Ping(Vec<u8>),
    Pong,
    Close,
}

/// 断片をつなぐ。
#[derive(Default)]
pub struct Assembler {
    buf: Vec<u8>,
    partial: Option<(u8, Vec<u8>)>,
}

impl Assembler {
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }
    /// 組み立て終わったメッセージを 1 つ返す（足りなければ None）。
    pub fn next_message(&mut self) -> Result<Option<Incoming>, String> {
        loop {
            let Some((f, used)) = decode_frame(&self.buf)? else {
                return Ok(None);
            };
            self.buf.drain(..used);
            match f.op {
                OP_PING => return Ok(Some(Incoming::Ping(f.payload))),
                OP_PONG => return Ok(Some(Incoming::Pong)),
                OP_CLOSE => return Ok(Some(Incoming::Close)),
                OP_TEXT | OP_BIN => {
                    if self.partial.is_some() {
                        return Err("断片の途中に新しいメッセージが来た".into());
                    }
                    if f.fin {
                        if f.op == OP_BIN {
                            continue; // バイナリは使わない（捨てる）
                        }
                        return Ok(Some(Incoming::Text(
                            String::from_utf8_lossy(&f.payload).into_owned(),
                        )));
                    }
                    self.partial = Some((f.op, f.payload));
                }
                OP_CONT => {
                    let Some((op, mut p)) = self.partial.take() else {
                        return Err("続きのフレームだけが来た".into());
                    };
                    p.extend_from_slice(&f.payload);
                    if p.len() > MAX_MESSAGE {
                        return Err("メッセージが大きすぎる".into());
                    }
                    if f.fin {
                        if op == OP_BIN {
                            continue;
                        }
                        return Ok(Some(Incoming::Text(
                            String::from_utf8_lossy(&p).into_owned(),
                        )));
                    }
                    self.partial = Some((op, p));
                }
                _ => return Err(format!("知らないオペコード {}", f.op)),
            }
        }
    }
}

/// つながった WebSocket（TCP の上）。
pub struct Client<S: Read + Write> {
    pub s: S,
    rng: Rng,
    pub asm: Assembler,
}

impl<S: Read + Write> Client<S> {
    /// 握手をする（`s` はつないだ直後の流れ）。握手の後ろに続いて届いたバイトも捨てない。
    pub fn handshake(mut s: S, host: &str, port: u16, path: &str) -> Result<Self, String> {
        let mut rng = Rng::new();
        let mut k = [0u8; 16];
        for c in k.chunks_mut(8) {
            c.copy_from_slice(&rng.next_u64().to_le_bytes());
        }
        let req = handshake_request(host, port, path, &base64(&k));
        s.write_all(req.as_bytes())
            .map_err(|e| format!("握手を送れない: {e}"))?;
        let mut got = Vec::new();
        let mut b = [0u8; 1024];
        let end = loop {
            let n = s
                .read(&mut b)
                .map_err(|e| format!("握手の応答を読めない: {e}"))?;
            if n == 0 {
                return Err("握手の途中で切れた".into());
            }
            got.extend_from_slice(&b[..n]);
            if let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            if got.len() > 16 * 1024 {
                return Err("握手の応答が長すぎる".into());
            }
        };
        check_handshake(&String::from_utf8_lossy(&got[..end]))?;
        let mut asm = Assembler::default();
        asm.push(&got[end..]);
        Ok(Self { s, rng, asm })
    }
    pub fn send(&mut self, op: u8, payload: &[u8]) -> io::Result<()> {
        let m = (self.rng.next_u64() as u32).to_le_bytes();
        self.s.write_all(&encode_frame(op, payload, m))
    }
    pub fn send_text(&mut self, t: &str) -> io::Result<()> {
        self.send(OP_TEXT, t.as_bytes())
    }
    /// 次のメッセージ。ping には pong を返す（呼び手にも知らせる）。読む時間切れは Ok(None)。
    pub fn poll(&mut self) -> Result<Option<Incoming>, String> {
        if let Some(m) = self.asm.next_message()? {
            if let Incoming::Ping(p) = &m {
                self.send(OP_PONG, p)
                    .map_err(|e| format!("pong を送れない: {e}"))?;
            }
            return Ok(Some(m));
        }
        let mut b = vec![0u8; 64 * 1024];
        match self.s.read(&mut b) {
            Ok(0) => Ok(Some(Incoming::Close)),
            Ok(n) => {
                self.asm.push(&b[..n]);
                let m = self.asm.next_message()?;
                if let Some(Incoming::Ping(p)) = &m {
                    self.send(OP_PONG, p)
                        .map_err(|e| format!("pong を送れない: {e}"))?;
                }
                Ok(m)
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(format!("読めない: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server_frame(fin: bool, op: u8, p: &[u8]) -> Vec<u8> {
        let mut f = vec![(if fin { 0x80 } else { 0 }) | op];
        if p.len() < 126 {
            f.push(p.len() as u8);
        } else {
            f.push(126);
            f.extend_from_slice(&(p.len() as u16).to_be_bytes());
        }
        f.extend_from_slice(p);
        f
    }

    #[test]
    fn url_is_split() {
        assert_eq!(
            parse_url("ws://192.0.2.5:8123/api/websocket").unwrap(),
            ("192.0.2.5".into(), 8123, "/api/websocket".into())
        );
        assert!(parse_url("wss://x/api").is_err());
        assert!(parse_url("http://x").is_err());
    }

    #[test]
    fn client_frames_are_masked_and_decode_back() {
        let p = vec![7u8; 300];
        let f = encode_frame(OP_TEXT, &p, [1, 2, 3, 4]);
        assert_eq!(f[0], 0x81);
        assert_eq!(f[1] & 0x80, 0x80, "マスクのビット");
        assert_eq!(f[1] & 0x7F, 126);
        assert_ne!(&f[8..], &p[..], "中身はマスクされている");
        let (d, used) = decode_frame(&f).unwrap().unwrap();
        assert_eq!(used, f.len());
        assert_eq!(d.payload, p);
        let small = encode_frame(OP_PONG, b"ab", [9, 9, 9, 9]);
        assert_eq!(small.len(), 2 + 4 + 2);
    }

    #[test]
    fn fragments_and_control_frames_in_between() {
        let mut a = Assembler::default();
        let mut b = server_frame(false, OP_TEXT, "こん".as_bytes());
        b.extend(server_frame(true, OP_PING, b"x"));
        b.extend(server_frame(false, OP_CONT, "に".as_bytes()));
        b.extend(server_frame(true, OP_CONT, "ちは".as_bytes()));
        // 1 バイトずつ渡しても組み立てられる
        let mut got = Vec::new();
        for c in b.chunks(1) {
            a.push(c);
            while let Some(m) = a.next_message().unwrap() {
                got.push(m);
            }
        }
        assert_eq!(
            got,
            vec![
                Incoming::Ping(b"x".to_vec()),
                Incoming::Text("こんにちは".into())
            ]
        );
    }

    #[test]
    fn bad_frames_are_errors() {
        let mut a = Assembler::default();
        a.push(&server_frame(true, OP_CONT, b"x"));
        assert!(a.next_message().is_err());
        let mut a = Assembler::default();
        a.push(&server_frame(false, OP_PING, b"x"));
        assert!(a.next_message().is_err());
    }

    #[test]
    fn handshake_checks_101_and_upgrade() {
        assert!(check_handshake(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n"
        )
        .is_ok());
        assert!(check_handshake("HTTP/1.1 404 Not Found\r\n\r\n").is_err());
        assert!(check_handshake("HTTP/1.1 101 OK\r\n\r\n").is_err());
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        assert_eq!(base64(b"ab"), "YWI=");
    }

    #[test]
    fn client_over_a_fake_stream() {
        struct Fake {
            input: std::io::Cursor<Vec<u8>>,
            out: Vec<u8>,
        }
        impl Read for Fake {
            fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
                self.input.read(b)
            }
        }
        impl Write for Fake {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.out.extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut input = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n".to_vec();
        input.extend(server_frame(true, OP_TEXT, br#"{"type":"auth_required"}"#));
        input.extend(server_frame(true, OP_PING, b"p"));
        let f = Fake {
            input: std::io::Cursor::new(input),
            out: Vec::new(),
        };
        let mut c = Client::handshake(f, "h", 8123, "/api/websocket").unwrap();
        assert!(String::from_utf8_lossy(&c.s.out).starts_with("GET /api/websocket HTTP/1.1"));
        assert_eq!(
            c.poll().unwrap(),
            Some(Incoming::Text(r#"{"type":"auth_required"}"#.into()))
        );
        let before = c.s.out.len();
        assert_eq!(c.poll().unwrap(), Some(Incoming::Ping(b"p".to_vec())));
        let pong = &c.s.out[before..];
        assert_eq!(pong[0], 0x8A, "pong を返した");
        assert_eq!(pong[1] & 0x80, 0x80, "pong もマスクされている");
        assert_eq!(c.poll().unwrap(), Some(Incoming::Close));
    }
}
