//! companion の Unix ソケット（companion の `--discord-audio`）への行き来。companion が待ち、こちらがつなぐ。
//!
//! 切れたら 0.5 秒から 10 秒まで間を延ばしながらつなぎ直す。つないだら `Hello`、通話に入っていれば続けて `Join` と `Company` を送る
//! （companion があとから立ち上がっても、通話の様子が揃うように）。
//! 切れている間の声は捨てる（あとからまとめて送ると、話した時刻とずれるため）。
use desk_companion_proto::audio_link::{encode, Decoder, Frame, VERSION};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::Duration;

const FIRST_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(10);
/// 送りの待ち行列。20 ms の声で 5 秒ほど。溢れた声は捨てる
const QUEUE: usize = 256;

pub type OnFrame = Arc<dyn Fn(Frame) + Send + Sync>;
pub type OnLog = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone)]
pub struct Link {
    tx: SyncSender<Frame>,
    joined: Arc<AtomicBool>,
    /// 通話にオーナーのほかの人もいる
    company: Arc<AtomicBool>,
    up: Arc<AtomicBool>,
}

impl Link {
    /// 声を送る（つながっていない・詰まっているときは捨てる）。
    pub fn send_audio(&self, rate: u32, samples: Vec<i16>) {
        if !self.up.load(Ordering::Relaxed) {
            return;
        }
        if let Err(TrySendError::Full(f) | TrySendError::Disconnected(f)) = self.tx.try_send(Frame::Audio { rate, samples }) {
            drop(f);
        }
    }

    /// チャットの文を渡す。companion につながっていない・詰まっているときは false（呼び手がそう伝える）。
    pub fn send_chat(&self, text: &str) -> bool {
        self.up.load(Ordering::Relaxed) && self.tx.try_send(Frame::ChatIn(text.to_string())).is_ok()
    }

    /// 通話に入った・出た。つながっていなくても覚えておき、つないだときに伝える。
    pub fn set_joined(&self, on: bool) {
        if self.joined.swap(on, Ordering::SeqCst) != on {
            if !on {
                // companion も `Leave` で「ほかの人がいる」を消すので、送らずに揃える
                self.company.store(false, Ordering::SeqCst);
            }
            let _ = self.tx.try_send(if on { Frame::Join } else { Frame::Leave });
        }
    }

    /// 通話にほかの人もいるか。通話の中で変わったときだけ伝える（`Join` のあとに呼ぶ）。
    pub fn set_company(&self, on: bool) {
        if self.joined.load(Ordering::SeqCst) && self.company.swap(on, Ordering::SeqCst) != on {
            let _ = self.tx.try_send(Frame::Company(on));
        }
    }

    pub fn is_up(&self) -> bool {
        self.up.load(Ordering::Relaxed)
    }
}

pub fn spawn(path: String, on_frame: OnFrame, log: OnLog) -> Link {
    let (tx, rx) = mpsc::sync_channel(QUEUE);
    let link = Link { tx, joined: Arc::new(AtomicBool::new(false)), company: Arc::new(AtomicBool::new(false)), up: Arc::new(AtomicBool::new(false)) };
    let l = link.clone();
    std::thread::spawn(move || run(path, rx, l, on_frame, log));
    link
}

fn run(path: String, rx: Receiver<Frame>, link: Link, on_frame: OnFrame, log: OnLog) {
    let mut backoff = FIRST_BACKOFF;
    let mut said_down = false;
    loop {
        match UnixStream::connect(&path) {
            Ok(s) => {
                backoff = FIRST_BACKOFF;
                said_down = false;
                log("companion につないだ");
                serve(s, &rx, &link, &on_frame, &log);
                link.up.store(false, Ordering::SeqCst);
                log("companion から切れた");
            }
            Err(e) if !said_down => {
                log(&format!("companion につなげない（{}）。つなぎ直し続ける", e.kind()));
                said_down = true;
            }
            Err(_) => {}
        }
        // 切れている間に溜まった枠は捨てる（入った・出たは `joined` が覚えている）
        let deadline = std::time::Instant::now() + backoff;
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

fn serve(mut s: UnixStream, rx: &Receiver<Frame>, link: &Link, on_frame: &OnFrame, log: &OnLog) {
    let mut hello = encode(&Frame::Hello { version: VERSION });
    if link.joined.load(Ordering::SeqCst) {
        hello.extend(encode(&Frame::Join));
        if link.company.load(Ordering::SeqCst) {
            hello.extend(encode(&Frame::Company(true)));
        }
    }
    if s.write_all(&hello).is_err() {
        return;
    }
    let Ok(mut r) = s.try_clone() else { return };
    let alive = Arc::new(AtomicBool::new(true));
    let (on, lg, al) = (on_frame.clone(), log.clone(), alive.clone());
    let reader = std::thread::spawn(move || {
        let mut d = Decoder::new();
        let mut b = [0u8; 8192];
        'outer: while let Ok(n) = r.read(&mut b) {
            if n == 0 {
                break;
            }
            d.push(&b[..n]);
            b[..n].fill(0);
            loop {
                match d.next_frame() {
                    Ok(Some(Frame::Hello { version })) if version != VERSION => {
                        lg(&format!("companion の枠の版が違う（{version}、こちらは {VERSION}）。切る"));
                        break 'outer;
                    }
                    Ok(Some(Frame::Hello { .. })) => {}
                    Ok(Some(f)) => on(f),
                    Ok(None) => break,
                    Err(e) => {
                        lg(&format!("companion からの枠が壊れている（{e}）。切る"));
                        break 'outer;
                    }
                }
            }
        }
        al.store(false, Ordering::SeqCst);
        let _ = r.shutdown(std::net::Shutdown::Both);
    });
    link.up.store(true, Ordering::SeqCst);
    while alive.load(Ordering::SeqCst) {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(f) => {
                if s.write_all(&encode(&f)).is_err() {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = s.shutdown(std::net::Shutdown::Both);
    let _ = reader.join();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::Mutex;

    fn read_frames(s: &mut UnixStream, n: usize) -> Vec<Frame> {
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut d = Decoder::new();
        let mut out = Vec::new();
        let mut b = [0u8; 4096];
        while out.len() < n {
            let k = s.read(&mut b).unwrap();
            assert!(k > 0, "切れた");
            d.push(&b[..k]);
            while let Some(f) = d.next_frame().unwrap() {
                out.push(f);
            }
        }
        out
    }

    fn wait_up(l: &Link) {
        for _ in 0..100 {
            if l.is_up() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("つながらない");
    }

    #[test]
    fn hello_join_audio_both_ways_and_rejoin_after_reconnect() {
        let dir = std::env::temp_dir().join(format!("dc-discord-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");
        let _ = std::fs::remove_file(&path);
        let ls = UnixListener::bind(&path).unwrap();
        let got: Arc<Mutex<Vec<Frame>>> = Arc::default();
        let g = got.clone();
        let link = spawn(
            path.to_str().unwrap().into(),
            Arc::new(move |f| g.lock().unwrap().push(f)),
            Arc::new(|_| {}),
        );
        let (mut c, _) = ls.accept().unwrap();
        assert_eq!(read_frames(&mut c, 1), vec![Frame::Hello { version: VERSION }]);
        wait_up(&link);
        link.set_joined(true);
        link.send_audio(16000, vec![1, 2]);
        assert_eq!(read_frames(&mut c, 2), vec![Frame::Join, Frame::Audio { rate: 16000, samples: vec![1, 2] }]);
        c.write_all(&encode(&Frame::Hello { version: VERSION })).unwrap();
        c.write_all(&encode(&Frame::Audio { rate: 24000, samples: vec![3] })).unwrap();
        c.write_all(&encode(&Frame::Stop)).unwrap();
        for _ in 0..100 {
            if got.lock().unwrap().len() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(*got.lock().unwrap(), vec![Frame::Audio { rate: 24000, samples: vec![3] }, Frame::Stop]);
        drop(c);
        // つなぎ直したら、通話に入っていることをもう一度伝える
        let (mut c, _) = ls.accept().unwrap();
        assert_eq!(read_frames(&mut c, 2), vec![Frame::Hello { version: VERSION }, Frame::Join]);
        wait_up(&link);
        // ほかの人がいるかは、変わったときだけ
        link.set_company(true);
        link.set_company(true);
        link.send_audio(16000, vec![4]);
        assert_eq!(read_frames(&mut c, 2), vec![Frame::Company(true), Frame::Audio { rate: 16000, samples: vec![4] }]);
        drop(c);
        // つなぎ直したら、ほかの人がいることも伝える
        let (mut c, _) = ls.accept().unwrap();
        assert_eq!(read_frames(&mut c, 3), vec![Frame::Hello { version: VERSION }, Frame::Join, Frame::Company(true)]);
        wait_up(&link);
        // 通話の外では送らない。出たら消える
        link.set_joined(false);
        link.set_company(true);
        link.set_joined(true);
        link.send_audio(16000, vec![5]);
        assert_eq!(
            read_frames(&mut c, 3),
            vec![Frame::Leave, Frame::Join, Frame::Audio { rate: 16000, samples: vec![5] }]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_wrong_version_from_the_companion_drops_the_connection() {
        let dir = std::env::temp_dir().join(format!("dc-discord-ver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");
        let _ = std::fs::remove_file(&path);
        let ls = UnixListener::bind(&path).unwrap();
        let _link = spawn(path.to_str().unwrap().into(), Arc::new(|_| {}), Arc::new(|_| {}));
        let (mut c, _) = ls.accept().unwrap();
        read_frames(&mut c, 1);
        c.write_all(&encode(&Frame::Hello { version: VERSION + 1 })).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut b = [0u8; 16];
        assert_eq!(c.read(&mut b).unwrap(), 0, "こちらから切る");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
