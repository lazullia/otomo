//! `--discord-audio SOCK`: discord-bridge と音を行き来する口（枠は `desk_companion_proto::audio_link`）。
//!
//! bridge が `Join`（通話に入った）を送ってから `Leave` までの間だけ、
//! - マイク（`LiveMic::poll`）は機器の音を捨て、届いたオーナーの声を代わりに話し始め/話し終えの見張りへ渡す
//! - 音の出口（`CpalOut` のコールバック）は機器に無音を書き、同じ声を bridge へ送る
//!
//! 出口のコールバックで送るので、声は実際の時間の速さで届き、再生の位置・口の動き・割り込みの決まりは家のときと同じに動く。
//! 鳴らし終えたら `End`、途中で止めたら（割り込み）`Stop` を送る。
//!
//! `Company(true)`（通話にほかの人もいる）の間は、家と同じく呼びかけが要る（`alone_in_call` が false）。
//! オーナーがほかの人に話した言葉にまで答えないため。
//!
//! チャット（通話の外でも）: `ChatIn` の文を溜め（`take_chat`）、本体はそれを聞き取った文と同じに扱う。
//! その回の間（`chat_turn`）は `ChatMute` が声を作らず（家のスピーカーは鳴らさない）、返事の文を `send_chat` で返す。
//!
//! 音声はメモリの中だけ（DC-ADR-3）。受け取った声は見張りに渡したら 0 で埋める。
use desk_companion_proto::audio::StreamResampler;
use desk_companion_proto::audio_link::{encode, Decoder, Frame, VERSION};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Mutex, OnceLock};
#[cfg(test)]
use std::time::Duration;

/// 受け取った声を溜める上限（秒）。見張りが読まない間（話している最中など）に溜まりすぎないように
const INBOX_S: usize = 2;
/// 送りの待ち行列（出口のコールバック 1 回分ずつ。10 ms なら 2.5 秒ほど）
const OUT_QUEUE: usize = 256;
/// 返事を待っているチャットの文の上限（溢れたら古いものを捨てる）
const CHAT_QUEUE: usize = 8;

#[derive(Default)]
pub struct Remote {
    active: AtomicBool,
    /// 通話にオーナーのほかの人もいる（`Company`）
    company: AtomicBool,
    /// 届いて、まだ返事をしていないチャットの文
    chat_in: Mutex<VecDeque<String>>,
    /// 今の回はチャット（声を作らず、返事を文字で返す）
    chat_turn: AtomicBool,
    inbox: Mutex<VecDeque<i16>>,
    in_rate: AtomicU32,
    out: Mutex<Option<SyncSender<Frame>>>,
    /// つないだ回数（つなぎ直したら前の読み手を黙らせるため）
    conn: AtomicU64,
}

static REMOTE: OnceLock<Remote> = OnceLock::new();

/// `--discord-audio` を付けたときだけある。
pub fn global() -> Option<&'static Remote> {
    REMOTE.get()
}

/// 今、Discord の通話の中か（付けていなければ false）。
pub fn active() -> bool {
    global().is_some_and(Remote::is_active)
}

/// 通話の中で、オーナーとふたりきりか（呼びかけなしで答えてよいか）。
pub fn alone_in_call() -> bool {
    global().is_some_and(|r| r.is_active() && !r.company.load(Ordering::SeqCst))
}

fn say(m: &str) {
    eprintln!("[discord-audio] {m}");
}

/// 返事を待っているチャットの文を 1 つ取り出す（`--discord-audio` が無ければ None）。
pub fn take_chat() -> Option<String> {
    global().and_then(|r| r.chat_in.lock().unwrap().pop_front())
}

/// 今の回がチャットか（声を作らず、返事を文字で返す）。
pub fn chat_turn() -> bool {
    global().is_some_and(|r| r.chat_turn.load(Ordering::SeqCst))
}

pub fn set_chat_turn(on: bool) {
    if let Some(r) = global() {
        r.chat_turn.store(on, Ordering::SeqCst);
    }
}

/// チャットの返事を bridge へ返す。つながっていなければ false。
pub fn send_chat(text: &str) -> bool {
    global().is_some_and(|r| {
        r.out
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|tx| tx.try_send(Frame::ChatOut(text.to_string())).is_ok())
    })
}

/// 呼びかけなしで答えてよいか（通話でふたりきり、またはチャットの回）。
pub fn answers_plain() -> bool {
    alone_in_call() || chat_turn()
}

/// ソケットを開き、bridge を待つ（1 本だけ。新しくつながったら前のは捨てる）。
pub fn listen(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    if let Ok(m) = std::fs::symlink_metadata(path) {
        if m.file_type().is_socket() {
            std::fs::remove_file(path).map_err(|e| format!("古いソケットを消せない: {e}"))?;
        } else {
            return Err(format!("{} はソケットでないファイル（消さない）", path.display()));
        }
    }
    let l = UnixListener::bind(path).map_err(|e| format!("ソケットを開けない: {e}"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).ok();
    let r = REMOTE.get_or_init(Remote::default);
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(c) = c else { continue };
            r.serve(c);
        }
    });
    Ok(())
}

impl Remote {
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    fn set_active(&self, on: bool) {
        if self.active.swap(on, Ordering::SeqCst) != on {
            say(if on { "通話に入った（マイクとスピーカーの代わりに Discord を使う）" } else { "通話から出た（家のマイクとスピーカーに戻す）" });
            if !on {
                self.set_company(false);
                self.wipe_inbox();
            }
        }
    }

    fn set_company(&self, on: bool) {
        if self.company.swap(on, Ordering::SeqCst) != on && self.is_active() {
            say(if on { "通話にほかの人もいる（呼びかけが要る）" } else { "通話はふたりきりになった（呼びかけなしで答える）" });
        }
    }

    fn wipe_inbox(&self) {
        let mut q = self.inbox.lock().unwrap();
        q.iter_mut().for_each(|s| *s = 0);
        q.clear();
    }

    fn serve(&'static self, c: UnixStream) {
        let id = self.conn.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = sync_channel(OUT_QUEUE);
        let _ = tx.try_send(Frame::Hello { version: VERSION });
        *self.out.lock().unwrap() = Some(tx);
        say("discord-bridge がつないだ");
        let Ok(w) = c.try_clone() else { return };
        std::thread::spawn(move || write_loop(w, rx));
        std::thread::spawn(move || {
            self.read_loop(c, id);
            if self.conn.load(Ordering::SeqCst) == id {
                *self.out.lock().unwrap() = None;
                self.set_active(false);
                say("discord-bridge から切れた");
            }
        });
    }

    fn read_loop(&self, mut c: UnixStream, id: u64) {
        let mut d = Decoder::new();
        let mut b = [0u8; 8192];
        while let Ok(n) = c.read(&mut b) {
            if n == 0 || self.conn.load(Ordering::SeqCst) != id {
                break;
            }
            d.push(&b[..n]);
            b[..n].fill(0);
            loop {
                match d.next_frame() {
                    Ok(Some(f)) => {
                        if !self.on_frame(f) {
                            let _ = c.shutdown(std::net::Shutdown::Both);
                            return;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        say(&format!("bridge からの枠が壊れている（{e}）。切る"));
                        let _ = c.shutdown(std::net::Shutdown::Both);
                        return;
                    }
                }
            }
        }
    }

    /// false なら切る。
    fn on_frame(&self, f: Frame) -> bool {
        match f {
            Frame::Hello { version } if version != VERSION => {
                say(&format!("bridge の枠の版が違う（{version}、こちらは {VERSION}）。切る"));
                return false;
            }
            Frame::Join => self.set_active(true),
            Frame::Leave => self.set_active(false),
            Frame::Company(on) => self.set_company(on),
            Frame::ChatIn(t) => {
                let t = t.trim().to_string();
                if !t.is_empty() {
                    let mut q = self.chat_in.lock().unwrap();
                    q.push_back(t);
                    if q.len() > CHAT_QUEUE {
                        q.pop_front();
                        say("チャットの文が溜まりすぎたので、古いものを捨てた");
                    }
                    say(&format!("チャットの文が届いた（待ち {} 件）", q.len()));
                }
            }
            Frame::Audio { rate, mut samples } => {
                if self.is_active() {
                    self.in_rate.store(rate, Ordering::Relaxed);
                    let mut q = self.inbox.lock().unwrap();
                    q.extend(samples.iter());
                    let cap = rate as usize * INBOX_S;
                    while q.len() > cap {
                        q.pop_front();
                    }
                }
                samples.fill(0);
            }
            _ => {}
        }
        true
    }

    /// 届いたオーナーの声を取り出す（周波数と並び）。
    fn take_input(&self) -> (u32, Vec<i16>) {
        let mut q = self.inbox.lock().unwrap();
        let v: Vec<i16> = q.drain(..).collect();
        (self.in_rate.load(Ordering::Relaxed), v)
    }

    /// 出口のコールバックから。通話の中なら送って true（機器には無音を書く）。
    pub fn tap(&self, rate: u32, mono: &[f32]) -> bool {
        if !self.is_active() {
            return false;
        }
        if let Some(tx) = self.out.lock().unwrap().as_ref() {
            let samples = mono.iter().map(|v| (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).collect();
            let _ = tx.try_send(Frame::Audio { rate, samples });
        }
        true
    }

    /// 1 回の声が終わった（`stopped` なら途中で止めた）。
    pub fn finish(&self, stopped: bool) {
        if !self.is_active() {
            return;
        }
        if let Some(tx) = self.out.lock().unwrap().as_ref() {
            let _ = tx.try_send(if stopped { Frame::Stop } else { Frame::End });
        }
    }
}

fn write_loop(mut w: UnixStream, rx: Receiver<Frame>) {
    while let Ok(f) = rx.recv() {
        if w.write_all(&encode(&f)).is_err() {
            break;
        }
    }
    let _ = w.shutdown(std::net::Shutdown::Both);
}

/// マイクの側の持ち物: 届いた声を、マイクの周波数に揃える（塊の境目をまたいで位置を持ち越す）。
#[derive(Default)]
pub struct MicTap {
    rs: Option<(u32, StreamResampler)>,
}

impl MicTap {
    /// 通話の中なら、マイクの代わりの声（`to_rate` に揃えたもの）を返す。外なら None。
    pub fn take(&mut self, to_rate: u32) -> Option<Vec<i16>> {
        let r = global().filter(|r| r.is_active());
        let Some(r) = r else {
            self.rs = None;
            return None;
        };
        let (rate, mut v) = r.take_input();
        if v.is_empty() || rate == 0 {
            return Some(Vec::new());
        }
        if self.rs.as_ref().is_none_or(|(r0, _)| *r0 != rate) {
            self.rs = Some((rate, StreamResampler::new(rate, to_rate)));
        }
        let out = self.rs.as_mut().unwrap().1.push(&v);
        v.fill(0);
        Some(out.iter().map(|x| (x.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).collect())
    }
}

/// 確かめ用: bridge の代わりにつなぐ。
#[cfg(test)]
fn connect(path: &Path) -> UnixStream {
    for _ in 0..100 {
        if let Ok(s) = UnixStream::connect(path) {
            return s;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("つながらない")
}

/// チャットの回（`chat_turn`）の間だけ、声を作らない包み。`begin` した文は作らず、次の `poll` で「作り終えた（声なし）」を返す。
/// 返事の決め方・前のやり取り・記憶は声の回と同じに進み、出口には何も渡らない（家のスピーカーは鳴らない）。
/// チャットの回でなければ、そのまま中の作り手に渡す。
pub struct ChatMute<'a> {
    inner: &'a mut dyn crate::voice::VoiceSource,
    on: fn() -> bool,
    pending: bool,
}

impl<'a> ChatMute<'a> {
    pub fn new(inner: &'a mut dyn crate::voice::VoiceSource) -> Self {
        Self { inner, on: chat_turn, pending: false }
    }
}

impl crate::voice::VoiceSource for ChatMute<'_> {
    fn name(&self) -> String {
        self.inner.name()
    }
    fn begin(&mut self, text: &str) -> Result<(), String> {
        if (self.on)() {
            self.pending = true;
            return Ok(());
        }
        self.inner.begin(text)
    }
    fn begin_whole(&mut self, text: &str) -> Result<(), String> {
        if (self.on)() {
            self.pending = true;
            return Ok(());
        }
        self.inner.begin_whole(text)
    }
    fn poll(&mut self) -> crate::voice::VoiceChunk {
        if (self.on)() {
            let done = std::mem::take(&mut self.pending);
            return crate::voice::VoiceChunk { samples: Vec::new(), rate: 0, done };
        }
        self.pending = false;
        self.inner.poll()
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
    fn warm(&mut self) -> bool {
        self.inner.warm()
    }
    fn next_chars(&self) -> Option<usize> {
        if (self.on)() {
            return None;
        }
        self.inner.next_chars()
    }
    fn continue_after(&mut self, early: &str, full: &str) -> bool {
        if (self.on)() {
            return true;
        }
        self.inner.continue_after(early, full)
    }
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

#[cfg(test)]
mod chat_mute_tests {
    use super::*;
    use crate::voice::{VoiceChunk, VoiceSource};

    #[derive(Default)]
    struct Rec {
        begun: Vec<String>,
    }
    impl VoiceSource for Rec {
        fn name(&self) -> String {
            "rec".into()
        }
        fn begin(&mut self, t: &str) -> Result<(), String> {
            self.begun.push(t.into());
            Ok(())
        }
        fn poll(&mut self) -> VoiceChunk {
            VoiceChunk { samples: vec![1; 10], rate: 16000, done: true }
        }
    }

    #[test]
    fn mutes_only_during_a_chat_turn() {
        let mut inner = Rec::default();
        {
            let mut m = ChatMute::new(&mut inner);
            m.on = || true;
            m.begin("返事").unwrap();
            let ch = m.poll();
            assert!(ch.done && ch.samples.is_empty(), "声を作らずに作り終える");
            let ch = m.poll();
            assert!(!ch.done && ch.samples.is_empty(), "作り終えたは 1 度だけ");
            m.on = || false;
            m.begin("声").unwrap();
            assert_eq!(m.poll().samples.len(), 10);
        }
        assert_eq!(inner.begun, vec!["声".to_string()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(mut f: impl FnMut() -> bool) {
        for _ in 0..200 {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("待ちきれない");
    }

    fn read_frames(s: &mut UnixStream, n: usize) -> Vec<Frame> {
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut d = Decoder::new();
        let mut out = Vec::new();
        let mut b = [0u8; 4096];
        while out.len() < n {
            let k = s.read(&mut b).unwrap();
            assert!(k > 0);
            d.push(&b[..k]);
            while let Some(f) = d.next_frame().unwrap() {
                out.push(f);
            }
        }
        out
    }

    /// グローバルは 1 つなので、ひとつの試験の中で順に確かめる
    #[test]
    fn join_routes_voice_both_ways_and_leave_or_disconnect_restores() {
        let dir = std::env::temp_dir().join(format!("dc-discord-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("d.sock");
        listen(&path).unwrap();
        let r = global().unwrap();
        let mut mic = MicTap::default();

        let mut c = connect(&path);
        assert_eq!(read_frames(&mut c, 1), vec![Frame::Hello { version: VERSION }]);
        assert!(mic.take(48000).is_none(), "入る前はマイクのまま");
        assert!(!r.tap(48000, &[0.5]), "入る前は機器へ出す");

        c.write_all(&encode(&Frame::Hello { version: VERSION })).unwrap();
        c.write_all(&encode(&Frame::Join)).unwrap();
        c.write_all(&encode(&Frame::Audio { rate: 16000, samples: vec![1000; 160] })).unwrap();
        wait(|| !r.inbox.lock().unwrap().is_empty());
        let got = mic.take(48000).unwrap();
        assert!((470..=480).contains(&got.len()), "16k → 48k: {}", got.len());
        assert_eq!(mic.take(48000).unwrap(), Vec::<i16>::new(), "取ったら空");

        assert!(r.tap(48000, &[0.5, -0.5]));
        r.finish(false);
        r.finish(true);
        assert_eq!(
            read_frames(&mut c, 3),
            vec![Frame::Audio { rate: 48000, samples: vec![16383, -16383] }, Frame::End, Frame::Stop]
        );

        // チャット: 届いた文を溜め、返事は ChatOut で返す（通話の中でも外でも）
        c.write_all(&encode(&Frame::ChatIn("  やあ \n".into()))).unwrap();
        c.write_all(&encode(&Frame::ChatIn("   ".into()))).unwrap();
        wait(|| !r.chat_in.lock().unwrap().is_empty());
        assert_eq!(take_chat().as_deref(), Some("やあ"));
        assert_eq!(take_chat(), None, "空の文は溜めない");
        assert!(!answers_plain() || alone_in_call());
        set_chat_turn(true);
        assert!(chat_turn() && answers_plain());
        set_chat_turn(false);
        assert!(send_chat("おう"));
        assert_eq!(read_frames(&mut c, 1), vec![Frame::ChatOut("おう".into())]);

        assert!(alone_in_call());
        c.write_all(&encode(&Frame::Company(true))).unwrap();
        wait(|| !alone_in_call());
        assert!(active(), "ほかの人がいても通話の中のまま");
        c.write_all(&encode(&Frame::Company(false))).unwrap();
        wait(alone_in_call);
        c.write_all(&encode(&Frame::Company(true))).unwrap();
        wait(|| !alone_in_call());

        c.write_all(&encode(&Frame::Leave)).unwrap();
        wait(|| !r.is_active());
        assert!(mic.take(48000).is_none());
        assert!(!r.company.load(Ordering::SeqCst), "出たら、ほかの人がいる印も消す");
        c.write_all(&encode(&Frame::Join)).unwrap();
        wait(alone_in_call);
        c.write_all(&encode(&Frame::Leave)).unwrap();
        wait(|| !r.is_active());

        // 入ったまま切れたら、家のマイクに戻す
        c.write_all(&encode(&Frame::Join)).unwrap();
        wait(|| r.is_active());
        drop(c);
        wait(|| !r.is_active());

        // 版が違えば切る
        let mut c = connect(&path);
        read_frames(&mut c, 1);
        c.write_all(&encode(&Frame::Hello { version: VERSION + 1 })).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut b = [0u8; 8];
        assert_eq!(c.read(&mut b).unwrap(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
