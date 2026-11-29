//! r26: LLM の返事を流れで受ける（`--llm-stream`）。llama-server の `stream: true`（SSE）を std だけで読む。
//! 返事の最初の区切りが揃ったら、全文を待たずに声を作り始めるために使う（`ReplyWorker` が `try_early` で渡す）。

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// SSE の 1 つの知らせ。
#[derive(Debug, Clone, PartialEq)]
pub enum SseEvent {
    /// 新しく届いた文の断片
    Delta(String),
    /// 終わりの理由（"stop"・"length" など）
    Finish(String),
    /// `data: [DONE]`
    Done,
    /// 流れの途中の誤り（`{"error": …}`）
    Error(String),
}

/// 行の途中で切れて届いても読める SSE の読み手。
#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
}

impl SseParser {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            let Some(d) = line.strip_prefix("data:") else {
                continue;
            };
            let d = d.trim();
            if d == "[DONE]" {
                out.push(SseEvent::Done);
                continue;
            }
            match serde_json::from_str::<serde_json::Value>(d) {
                Ok(v) => {
                    if let Some(e) = v.get("error") {
                        let m = e["message"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| e.to_string());
                        out.push(SseEvent::Error(m.chars().take(200).collect()));
                        continue;
                    }
                    let c = &v["choices"][0];
                    if let Some(t) = c["delta"]["content"].as_str() {
                        if !t.is_empty() {
                            out.push(SseEvent::Delta(t.to_string()));
                        }
                    }
                    if let Some(f) = c["finish_reason"].as_str() {
                        out.push(SseEvent::Finish(f.to_string()));
                    }
                }
                Err(e) => out.push(SseEvent::Error(format!("JSON を読めない: {e}"))),
            }
        }
        out
    }
}

/// `Transfer-Encoding: chunked` を届いた順にほどく。
#[derive(Default)]
pub struct Dechunker {
    buf: Vec<u8>,
    left: usize,
    skip_crlf: bool,
    pub done: bool,
}

impl Dechunker {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            if self.done {
                self.buf.clear();
                return out;
            }
            if self.skip_crlf {
                if self.buf.len() < 2 {
                    return out;
                }
                self.buf.drain(..2);
                self.skip_crlf = false;
            }
            if self.left > 0 {
                let n = self.left.min(self.buf.len());
                if n == 0 {
                    return out;
                }
                out.extend(self.buf.drain(..n));
                self.left -= n;
                if self.left == 0 {
                    self.skip_crlf = true;
                }
                continue;
            }
            let Some(i) = self.buf.windows(2).position(|w| w == b"\r\n") else {
                return out;
            };
            let head: Vec<u8> = self.buf.drain(..i + 2).collect();
            let size = String::from_utf8_lossy(&head[..i]);
            let size = size.split(';').next().unwrap_or("").trim();
            match usize::from_str_radix(size, 16) {
                Ok(0) | Err(_) => self.done = true,
                Ok(n) => self.left = n,
            }
        }
    }
}

/// 流れで読んだ結果。
#[derive(Debug, Default, PartialEq)]
pub struct StreamResult {
    pub text: String,
    pub finish: Option<String>,
    pub done: bool,
    pub error: Option<String>,
}

/// 届いた知らせを順にまとめる（`on_text` は文が伸びるたびに今までの全体で呼ぶ）。
pub fn collect(events: Vec<SseEvent>, r: &mut StreamResult, on_text: &mut dyn FnMut(&str)) {
    for e in events {
        match e {
            SseEvent::Delta(t) => {
                r.text.push_str(&t);
                on_text(&r.text);
            }
            SseEvent::Finish(f) => r.finish = Some(f),
            SseEvent::Done => r.done = true,
            SseEvent::Error(m) => r.error = Some(m),
        }
    }
}

/// 流れの POST。HTTP の本文を届いた順に SSE として読み、`on_text` を呼ぶ。時間の上限を超えたら誤り（止まらない）。
pub fn post_stream(
    addr: &str,
    path: &str,
    body: &str,
    timeout: Duration,
    on_text: &mut dyn FnMut(&str),
) -> Result<StreamResult, String> {
    post_stream_until(addr, path, body, timeout, on_text, &|| false)
}

/// 途中でやめたときの誤りの文（`post_stream_until`）
pub const STREAM_STOPPED: &str = "途中でやめた";

/// r63: `post_stream` に、やめる印を足したもの。`stop` が真になったら（100 ms ごとに見る）つなぎを切って `STREAM_STOPPED` を返す。
/// llama-server は流れのつなぎが切れると作るのをやめて枠を空ける（r63 で実測）
pub fn post_stream_until(
    addr: &str,
    path: &str,
    body: &str,
    timeout: Duration,
    on_text: &mut dyn FnMut(&str),
    stop: &dyn Fn() -> bool,
) -> Result<StreamResult, String> {
    let deadline = Instant::now() + timeout;
    let sa = addr
        .to_socket_addrs()
        .map_err(|e| format!("宛先を読めない {addr}: {e}"))?
        .next()
        .ok_or("宛先が無い")?;
    let mut s =
        TcpStream::connect_timeout(&sa, timeout).map_err(|e| format!("つなげない {addr}: {e}"))?;
    let left = |d: Instant| {
        d.saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1))
    };
    s.set_write_timeout(Some(left(deadline))).ok();
    let req = format!("POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nAccept: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    s.write_all(req.as_bytes())
        .map_err(|e| format!("送れない: {e}"))?;
    let mut head: Option<(u16, bool)> = None;
    let mut raw = Vec::new();
    let mut de = Dechunker::default();
    let mut sse = SseParser::default();
    let mut res = StreamResult::default();
    let mut err_body = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if stop() {
            let _ = s.shutdown(std::net::Shutdown::Both);
            return Err(STREAM_STOPPED.into());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "返事の時間切れ（{:.1} 秒、流れの途中）",
                timeout.as_secs_f32()
            ));
        }
        s.set_read_timeout(Some(left(deadline).min(Duration::from_millis(100))))
            .ok();
        let n = match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(e) => return Err(format!("読めない: {e}")),
        };
        let mut data: &[u8] = &chunk[..n];
        if head.is_none() {
            raw.extend_from_slice(data);
            let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let h = String::from_utf8_lossy(&raw[..i]).to_string();
            let code: u16 = h
                .split_whitespace()
                .nth(1)
                .and_then(|c| c.parse().ok())
                .ok_or("状態の番号が無い")?;
            let chunked = h
                .to_ascii_lowercase()
                .contains("transfer-encoding: chunked");
            head = Some((code, chunked));
            raw.drain(..i + 4);
            data = &[];
            let rest = std::mem::take(&mut raw);
            feed(
                &rest,
                code,
                chunked,
                &mut de,
                &mut sse,
                &mut res,
                &mut err_body,
                on_text,
            );
        }
        let (code, chunked) = head.unwrap();
        feed(
            data,
            code,
            chunked,
            &mut de,
            &mut sse,
            &mut res,
            &mut err_body,
            on_text,
        );
        if res.done || res.error.is_some() || (chunked && de.done) {
            break;
        }
    }
    match head {
        None => Err("返事の形が違う（見出しが無い）".into()),
        Some((200, _)) => Ok(res),
        Some((code, _)) => Err(format!(
            "HTTP {code}: {}",
            String::from_utf8_lossy(&err_body)
                .chars()
                .take(200)
                .collect::<String>()
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn feed(
    data: &[u8],
    code: u16,
    chunked: bool,
    de: &mut Dechunker,
    sse: &mut SseParser,
    res: &mut StreamResult,
    err_body: &mut Vec<u8>,
    on_text: &mut dyn FnMut(&str),
) {
    if data.is_empty() {
        return;
    }
    let body = if chunked {
        de.push(data)
    } else {
        data.to_vec()
    };
    if code != 200 {
        err_body.extend(body);
        return;
    }
    collect(sse.push(&body), res, on_text);
}

/// r26: 流れの途中の文から、返事の最初の区切りが揃ったかを見る。揃ったらその区切りを返す。
/// 区切りは `SentenceSplit::split_first` と同じ決まり。最初の区切りの後に `min_chars` 字以上が届いていれば、
/// 最後の短い残りが最初の区切りにつながることは無いので、全文の区切りと同じになる。
/// `max_chars` を超える位置で終わる区切りは渡さない（全文は長さの上限で切られるため）。
pub fn first_ready(
    shaped_prefix: &str,
    first_min: usize,
    min_chars: usize,
    max_chars: usize,
) -> Option<String> {
    let mut cur = String::new();
    let mut n = 0usize;
    let mut chars = shaped_prefix.chars();
    for ch in chars.by_ref() {
        cur.push(ch);
        n += 1;
        let end = matches!(ch, '。' | '！' | '？' | '!' | '?' | '、' | ',');
        if end && n >= first_min.max(1) {
            break;
        }
    }
    let ends = cur
        .chars()
        .last()
        .is_some_and(|c| matches!(c, '。' | '！' | '？' | '!' | '?' | '、' | ','));
    if !ends || n < first_min.max(1) || n > max_chars {
        return None;
    }
    let after = chars.filter(|c| !c.is_whitespace()).count();
    (after >= min_chars.max(1)).then_some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(t: &str) -> String {
        format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{t}\"}},\"finish_reason\":null}}]}}\n\n")
    }

    #[test]
    fn sse_reads_split_lines_done_and_finish() {
        let mut p = SseParser::default();
        let all = format!(
            "{}{}data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n",
            d("いいね、"),
            d("行こう。")
        );
        let b = all.as_bytes();
        let mut ev = Vec::new();
        // 1 バイトずつ（行・字の途中で切れる）
        for i in 0..b.len() {
            ev.extend(p.push(&b[i..i + 1]));
        }
        assert_eq!(
            ev,
            vec![
                SseEvent::Delta("いいね、".into()),
                SseEvent::Delta("行こう。".into()),
                SseEvent::Finish("stop".into()),
                SseEvent::Done
            ]
        );
    }

    #[test]
    fn sse_error_mid_stream_and_bad_json() {
        let mut p = SseParser::default();
        let ev = p.push(
            format!(
                "{}data: {{\"error\":{{\"message\":\"boom\"}}}}\n\ndata: {{oops\n",
                d("うん")
            )
            .as_bytes(),
        );
        assert_eq!(ev[0], SseEvent::Delta("うん".into()));
        assert_eq!(ev[1], SseEvent::Error("boom".into()));
        assert!(matches!(ev[2], SseEvent::Error(_)));
        let mut r = StreamResult::default();
        let mut seen = Vec::new();
        collect(ev, &mut r, &mut |t| seen.push(t.to_string()));
        assert_eq!(r.text, "うん");
        assert!(r.error.is_some() && !r.done);
        assert_eq!(seen, vec!["うん".to_string()]);
    }

    #[test]
    fn dechunk_in_pieces() {
        let body = "5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let mut de = Dechunker::default();
        let mut out = Vec::new();
        for b in body.as_bytes().chunks(3) {
            out.extend(de.push(b));
        }
        assert_eq!(String::from_utf8(out).unwrap(), "hello world");
        assert!(de.done);
    }

    #[test]
    fn first_chunk_is_released_only_when_it_cannot_change() {
        // 区切り 8 字: 「いいね、」（4 字）は短いので次とつながる
        assert_eq!(first_ready("いいね、一緒に歩", 8, 8, 80), None);
        assert_eq!(first_ready("いいね、一緒に歩こう！", 8, 8, 80), None); // 後ろがまだ 0 字
        assert_eq!(first_ready("いいね、一緒に歩こう！お茶も", 8, 8, 80), None); // 後ろ 3 字（つながりうる）
        assert_eq!(
            first_ready("いいね、一緒に歩こう！お茶も飲もうね。", 8, 8, 80).as_deref(),
            Some("いいね、一緒に歩こう！")
        );
        // 長さの上限を超える区切りは渡さない
        assert_eq!(
            first_ready("いいね、一緒に歩こう！お茶も飲もうね。", 8, 8, 10),
            None
        );
        // 全文の区切りと同じ
        let full = "いいね、一緒に歩こう！お茶も飲もうね。";
        let early = first_ready(full, 8, 8, 80).unwrap();
        let s =
            crate::voice::SentenceSplit::<crate::voice::FakeVoice>::split_first(full, 8, 8, true);
        assert_eq!(s[0], early);
    }

    #[test]
    fn post_stream_reads_a_fake_server_and_never_hangs() {
        use std::net::TcpListener;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let th = std::thread::spawn(move || {
            // 1 つ目: chunked で 2 断片と DONE。2 つ目: 途中で黙る（時間切れになること）
            for k in 0..2 {
                let (mut s, _) = l.accept().unwrap();
                let mut b = [0u8; 4096];
                let _ = s.read(&mut b);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n");
                let e = d("うん、");
                let _ = s.write_all(format!("{:x}\r\n{e}\r\n", e.len()).as_bytes());
                if k == 0 {
                    let e2 = format!("{}data: [DONE]\n\n", d("元気だよ。"));
                    let _ = s.write_all(format!("{:x}\r\n{e2}\r\n0\r\n\r\n", e2.len()).as_bytes());
                } else {
                    std::thread::sleep(Duration::from_millis(1500));
                }
            }
        });
        let mut seen = 0;
        let r = post_stream(
            &addr,
            "/v1/chat/completions",
            "{}",
            Duration::from_secs(3),
            &mut |_| seen += 1,
        )
        .unwrap();
        assert_eq!(r.text, "うん、元気だよ。");
        assert!(r.done && seen == 2);
        let t = Instant::now();
        let e = post_stream(
            &addr,
            "/v1/chat/completions",
            "{}",
            Duration::from_millis(500),
            &mut |_| {},
        );
        assert!(e.is_err() && t.elapsed() < Duration::from_secs(2), "{e:?}");
        th.join().unwrap();
    }

    #[test]
    fn worker_sends_the_first_chunk_early_then_the_whole_reply() {
        use crate::llm::{HttpReplier, ReplyStyle, ReplyWorker};
        use std::net::TcpListener;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let th = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0u8; 8192];
            let _ = s.read(&mut b);
            assert!(String::from_utf8_lossy(&b).contains("\"stream\":true"));
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n");
            for t in ["いいね、", "一緒に歩こう！", "お茶も"] {
                let _ = s.write_all(d(t).as_bytes());
                std::thread::sleep(Duration::from_millis(30));
            }
            let _ = s.write_all(d("飲もうね。").as_bytes());
            std::thread::sleep(Duration::from_millis(400));
            let _ = s.write_all(b"data: [DONE]\n\n");
        });
        let st = ReplyStyle {
            stream: Some((8, 8)),
            ..ReplyStyle::plain()
        };
        let w = ReplyWorker::spawn(
            Box::new(HttpReplier::new(&addr, "m", st.clone())),
            st,
            Duration::from_secs(3),
        );
        assert!(w.submit("ねえ"));
        let t = Instant::now();
        let mut early = None;
        while t.elapsed() < Duration::from_secs(2) && early.is_none() {
            early = w.try_early();
            assert!(w.try_reply().is_none() || early.is_some());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(early.as_deref(), Some("いいね、一緒に歩こう！"));
        let r = w.wait_reply(Duration::from_secs(3)).unwrap();
        assert!(r.from_llm);
        assert_eq!(r.text, "いいね、一緒に歩こう！お茶も飲もうね。");
        // r133: 最初の字の時刻は、終わり（[DONE] の 400 ms 前より前）より早い
        let f = r.first_ms.expect("流れなら最初の字の時刻がある");
        assert!(f + 300 <= r.ms, "最初の字 {f} ms・終わり {} ms", r.ms);
        th.join().unwrap();
    }
}
