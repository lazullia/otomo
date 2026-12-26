//! r96: 窓の絵をブラウザに流す（`--web-view ADDR:PORT`、既定オフ。オーナーの話 2026-11-09「サイドカーだと iPad ついてないと
//! 移動させられないから、ブラウザを表示する形の方がいいのかもしれない」、選択「A（できあがった絵を流す）で。LAN に 1 つ開けてよい」）。
//!
//! - 描いた絵（窓と同じもの）を、見ている人がいるときだけ `fps` ごとに写し、別の糸で JPEG にする（Mac の ImageIO。外の crate は足さない）
//! - HTTP（std だけ）: `/?k=合言葉` が全画面の頁、`/stream?k=…` が MJPEG（multipart/x-mixed-replace）、`/frame.jpg?k=…` が 1 枚。
//!   合言葉が違えば 403。声とマイクは Mac のまま（見せるだけ）
//! - 合言葉は起動のたびに作るのではなく、ファイル（0600）に置いて使い回す（iPad のブックマークが変わらないように）
//! - r104: `/audio?k=…` が声の流れ（16 bit の PCM。区切りごとに 8 バイトの頭 = 周波数・標本の数、どちらも u32 LE）。
//!   頁の「音を iPad で鳴らす」を押すと Web Audio で鳴らす。流すのは本体が渡したものだけ（`--web-view-story-audio` の
//!   ときのおやすみモードの声、r159 の読み上げの声も同じ）。声はメモリの中だけで、溜めない（聞いている人がいないときは捨てる）。
//!   r160: 途切れ印（周波数 `AUDIO_CUT_RATE` = u32 の最大、標本は空）で、頁は今並べている声をすぐ止める
//! - r113: `/stories?k=…` が台本を置く頁（`story_drop`）。`/stories/list` が一覧、`POST /stories/put?name=…` で置く、
//!   `POST /stories/delete?name=…` で消す
//! - r159: `--script-read` のとき、`POST /stories/play?name=…`・`/stories/stop`・`/stories/pause`・`/stories/resume` と
//!   `GET /stories/status`（台本の中身は入れない JSON）。頼みは名前だけを本体の輪へ積む（声はこの糸で作らない）。
//!   合言葉が無い（`off`）ときは断る（本体も `--script-read` に合言葉を要る）

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// 写した絵（0RGB）と、できた JPEG
#[derive(Default)]
struct Shared {
    raw: Option<(Vec<u32>, usize, usize)>,
    raw_seq: u64,
    jpeg: Option<Arc<Vec<u8>>>,
    jpeg_seq: u64,
}

/// r104: 声の流れ（聞いている頁ごとに、自分の番号から先を読む）
#[derive(Default)]
struct AudioQ {
    seq: u64,
    chunks: std::collections::VecDeque<(u64, u32, Arc<Vec<i16>>)>,
}
/// 溜める区切りの上限（聞き手が遅れたら古いものから捨てる）
const AUDIO_KEEP: usize = 256;
/// 声が無いときに送る空の区切りの間（つながっているか確かめる）
const AUDIO_PING: Duration = Duration::from_secs(5);
/// r160: 途切れ印の周波数（標本は空）。頁は今並べている声をすぐ止め、このあとから新しく鳴らす
pub const AUDIO_CUT_RATE: u32 = u32::MAX;

type AudioShared = Arc<(Mutex<AudioQ>, Condvar)>;

pub const TOUCH_BODY_MAX: usize = 16 * 1024;
pub const TOUCH_KEEP: usize = 8;
pub const ACTION_KEEP: usize = 4;
pub const SAY_BODY_MAX: usize = 2048;
pub const SAY_MAX_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WebTouch {
    pub gesture: Option<crate::touch::Gesture>,
    pub stroke: bool,
    pub pos: Option<(f32, f32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebAction {
    Play,
    TogglePomo,
    Talk,
    ToggleMute,
    Look,
    ToggleWatch,
    Say(String),
}

type TouchQ = Arc<(std::sync::atomic::AtomicBool, Mutex<std::collections::VecDeque<WebTouch>>)>;
type StatusCell = Arc<Mutex<String>>;
type ActionQ = Arc<Mutex<std::collections::VecDeque<WebAction>>>;

pub struct WebView {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    audio: AudioShared,
    listeners: Arc<AtomicUsize>,
    viewers: Arc<AtomicUsize>,
    touch: TouchQ,
    status: StatusCell,
    actions: ActionQ,
    every: Duration,
    last: Option<Instant>,
    /// 待ち受けている所
    pub addr: std::net::SocketAddr,
}

impl WebView {
    /// 待ち受けを始める。合言葉はファイルから読み、無ければ作って 0600 で置く
    pub fn start(
        addr: &str,
        fps: u32,
        quality: f64,
        token_file: &Path,
        stories: Option<PathBuf>,
        script: Option<crate::script_read::Remote>,
        memory: Option<crate::memory::page::Remote>,
    ) -> Result<(Self, String), String> {
        // r96: 「off」なら合言葉なし。そのときは家の中（プライベートの IP）からだけ受ける
        let token = if token_file.as_os_str() == "off" {
            String::new()
        } else {
            token(token_file)?
        };
        let l = TcpListener::bind(addr).map_err(|e| format!("{addr} で待ち受けられない: {e}"))?;
        let bound = l.local_addr().map_err(|e| e.to_string())?;
        let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let viewers = Arc::new(AtomicUsize::new(0));
        let audio: AudioShared = Arc::new((Mutex::new(AudioQ::default()), Condvar::new()));
        let listeners = Arc::new(AtomicUsize::new(0));
        let touch: TouchQ = Arc::default();
        let status: StatusCell = Arc::new(Mutex::new("{}".to_string()));
        let actions: ActionQ = Arc::default();
        // JPEG にする糸（新しい絵が来たら 1 回）
        {
            let shared = shared.clone();
            std::thread::spawn(move || {
                let mut done = 0u64;
                loop {
                    let (lock, cv) = &*shared;
                    let (px, w, h, seq) = {
                        let mut g = lock.lock().unwrap();
                        while g.raw_seq == done {
                            g = cv.wait(g).unwrap();
                        }
                        let Some((px, w, h)) = g.raw.take() else {
                            done = g.raw_seq;
                            continue;
                        };
                        (px, w, h, g.raw_seq)
                    };
                    done = seq;
                    if let Some(j) = encode_jpeg(&px, w, h, quality) {
                        let mut g = lock.lock().unwrap();
                        g.jpeg = Some(Arc::new(j));
                        g.jpeg_seq += 1;
                        cv.notify_all();
                    }
                }
            });
        }
        {
            let (shared, viewers, token) = (shared.clone(), viewers.clone(), token.clone());
            let (audio, listeners) = (audio.clone(), listeners.clone());
            let touch = touch.clone();
            let status = status.clone();
            let actions = actions.clone();
            let stories = Arc::new(stories);
            std::thread::spawn(move || {
                for s in l.incoming().flatten() {
                    let (shared, viewers, token) = (shared.clone(), viewers.clone(), token.clone());
                    let (audio, listeners) = (audio.clone(), listeners.clone());
                    let (stories, script) = (stories.clone(), script.clone());
                    let memory = memory.clone();
                    let touch = touch.clone();
                    let status = status.clone();
                    let actions = actions.clone();
                    std::thread::spawn(move || {
                        let _ = serve(
                            s,
                            &shared,
                            &viewers,
                            &token,
                            &audio,
                            &listeners,
                            (
                                stories.as_deref(),
                                script.as_ref(),
                                memory.as_ref(),
                                &touch,
                                &status,
                                &actions,
                            ),
                        );
                    });
                }
            });
        }
        Ok((
            Self {
                shared,
                audio,
                listeners,
                viewers,
                touch,
                status,
                actions,
                every: Duration::from_millis(1000 / fps.clamp(1, 60) as u64),
                last: None,
                addr: bound,
            },
            token,
        ))
    }

    /// 描くたびに呼ぶ。見ている人がいて、前に写してから `every` たっていれば写す
    pub fn offer(&mut self, buf: &[u32], w: usize, h: usize) {
        if self.viewers.load(Ordering::Relaxed) == 0 {
            return;
        }
        if self.last.is_some_and(|t| t.elapsed() < self.every) {
            return;
        }
        self.last = Some(Instant::now());
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock().unwrap();
        g.raw = Some((buf[..w * h].to_vec(), w, h));
        g.raw_seq += 1;
        cv.notify_all();
    }

    pub fn set_touch(&self, on: bool) {
        self.touch.0.store(on, Ordering::Relaxed);
    }

    pub fn take_touches(&self) -> Vec<crate::touch::Gesture> {
        self.touch
            .1
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .filter_map(|t| t.gesture)
            .collect()
    }

    pub fn take_web_touches(&self) -> Vec<WebTouch> {
        self.touch
            .1
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    pub fn set_status(&self, json: String) {
        if let Ok(mut g) = self.status.lock() {
            *g = json;
        }
    }

    pub fn take_actions(&self) -> Vec<WebAction> {
        self.actions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    pub fn viewers(&self) -> usize {
        self.viewers.load(Ordering::Relaxed)
    }

    /// r104: 声を聞いている頁の数（`/audio` につながっている数）
    pub fn audio_listeners(&self) -> usize {
        self.listeners.load(Ordering::Relaxed)
    }

    /// r160: 今積んである声の区切りを捨て、途切れ印を流す（頁が今の段をすぐ止められるように）。
    /// 聞いている頁が無くても、溜まっている分は捨てる
    pub fn cut_audio(&self) {
        let (lock, cv) = &*self.audio;
        let mut q = lock.lock().unwrap();
        q.chunks.clear();
        q.seq += 1;
        let seq = q.seq;
        q.chunks
            .push_back((seq, AUDIO_CUT_RATE, Arc::new(Vec::new())));
        cv.notify_all();
    }

    /// r104: 声の区切りを流す（聞いている頁が無ければ捨てる）
    pub fn push_audio(&self, rate: u32, samples: &[i16]) {
        if samples.is_empty() || rate == 0 || self.audio_listeners() == 0 {
            return;
        }
        let (lock, cv) = &*self.audio;
        let mut q = lock.lock().unwrap();
        q.seq += 1;
        let seq = q.seq;
        q.chunks.push_back((seq, rate, Arc::new(samples.to_vec())));
        while q.chunks.len() > AUDIO_KEEP {
            q.chunks.pop_front();
        }
        cv.notify_all();
    }
}

/// JSON 文字列リテラルの中身として安全にエスケープする（引用符は含まない）
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// r104: 声の区切りの形（頭 8 バイト + 16 bit LE）
pub fn audio_frame(rate: u32, samples: &[i16]) -> Vec<u8> {
    let mut b = Vec::with_capacity(8 + samples.len() * 2);
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    for x in samples {
        b.extend_from_slice(&x.to_le_bytes());
    }
    b
}

/// `seen` より新しい声の区切りを待つ（`AUDIO_PING` まで）。来なければ空
/// 声の区切り（周波数, 標本）
type AudioChunk = (u32, Arc<Vec<i16>>);

fn wait_audio(audio: &AudioShared, seen: u64) -> (Vec<AudioChunk>, u64) {
    let (lock, cv) = &**audio;
    let g = lock.lock().unwrap();
    let (g, _) = cv
        .wait_timeout_while(g, AUDIO_PING, |q| q.seq <= seen)
        .unwrap();
    let out = g
        .chunks
        .iter()
        .filter(|(n, _, _)| *n > seen)
        .map(|(_, r, c)| (*r, c.clone()))
        .collect();
    (out, g.seq.max(seen))
}

fn token(path: &Path) -> Result<String, String> {
    if let Ok(t) = std::fs::read_to_string(path) {
        let t = t.trim().to_string();
        if t.len() >= 16 {
            return Ok(t);
        }
    }
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
        .map_err(|e| format!("合言葉を作れない: {e}"))?;
    let t: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
        .and_then(|mut f| f.write_all(t.as_bytes()))
        .map_err(|e| format!("合言葉を {} に置けない: {e}", path.display()))?;
    Ok(t)
}

/// 合言葉を、かかる時間が中身で変わらないように比べる
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |x, (p, q)| x | (p ^ q)) == 0
}

/// 家の中の IP か（ループバック・プライベート・リンクローカル）
fn home_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local(),
        std::net::IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return home_ip(std::net::IpAddr::V4(v4));
            }
            let s = v.segments()[0];
            v.is_loopback() || (s & 0xfe00) == 0xfc00 || (s & 0xffc0) == 0xfe80
        }
    }
}

/// 頼みの 1 行目から (道, k)
/// r105: `%XX` を戻す（UTF-8 にならなければそのまま）
fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (
            b[i],
            b.get(i + 1).and_then(|&c| hex(c)),
            b.get(i + 2).and_then(|&c| hex(c)),
        ) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn parse_request(line: &str) -> Option<(String, Option<String>)> {
    let mut it = line.split_whitespace();
    if it.next()? != "GET" {
        return None;
    }
    let target = it.next()?;
    let (path, q) = target.split_once('?').unwrap_or((target, ""));
    let k = q
        .split('&')
        .find_map(|kv| kv.strip_prefix("k="))
        .map(str::to_string);
    Some((path.to_string(), k))
}

const PAGE: &str = r##"<!doctype html><html lang="ja"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<meta name="apple-mobile-web-app-capable" content="yes"><title>desk-companion</title>
<style>html,body{margin:0;height:100%;background:#edf2f7;overflow:hidden;overscroll-behavior:none;touch-action:none}
body{position:fixed;inset:0}
img{position:fixed;inset:0;width:100%;height:100%;object-fit:contain;display:block;touch-action:none;-webkit-user-select:none;user-select:none;-webkit-touch-callout:none;-webkit-user-drag:none}
#b,#a,.act{position:fixed;font:13px sans-serif;padding:7px 11px;border:0;border-radius:999px;background:#0004;color:#fff;backdrop-filter:blur(4px);-webkit-backdrop-filter:blur(4px);transition:opacity .4s,background .2s}#b{bottom:12px;right:12px}#a{bottom:12px;left:12px}#st{position:fixed;top:12px;left:12px;font:12px sans-serif;padding:6px 10px;border-radius:999px;background:#0004;color:#fff;pointer-events:none;opacity:0;transition:opacity .4s}#links{position:fixed;top:46px;left:12px;display:flex;gap:6px;transition:opacity .4s}.lnk{display:none;font:12px sans-serif;padding:5px 10px;border-radius:999px;background:#0004;color:#fff;text-decoration:none;backdrop-filter:blur(4px);-webkit-backdrop-filter:blur(4px)}#bar{position:fixed;top:12px;right:12px;display:flex;gap:6px;flex-wrap:wrap;justify-content:flex-end;max-width:65vw;transition:opacity .4s}.act{position:static}.act.ok{background:#2d8a4ecc}.act.on{background:#b45309cc}#saybox{position:fixed;bottom:56px;left:50%;transform:translateX(-50%);display:none;gap:6px;align-items:center;width:min(92vw,420px);padding:6px 8px;border-radius:999px;background:#0007;backdrop-filter:blur(6px);-webkit-backdrop-filter:blur(6px);z-index:10}#saybox.open{display:flex}#sayin{flex:1;min-width:0;border:0;outline:0;background:transparent;color:#fff;font:14px sans-serif;padding:4px 8px}#sayin::placeholder{color:#fff9}.hud-dim #bar,.hud-dim #b,.hud-dim #a,.hud-dim #st,.hud-dim #links{opacity:.18!important}</style></head>
<body><img id="v" alt="" draggable="false"><div id="st"></div><div id="links"><a class="lnk" id="lmem" href="#">記憶・日記</a><a class="lnk" id="lsto" href="#">台本</a></div><div id="bar"><button class="act" id="talk">話しかける</button><button class="act" id="saybtn">入力</button><button class="act" id="look">部屋を見る</button><button class="act" id="watch" style="display:none">見守り</button><button class="act" id="play">猫じゃらし</button><button class="act" id="pomo">集中</button><button class="act" id="mute">ミュート</button></div><form id="saybox"><input id="sayin" type="text" maxlength="200" placeholder="ルナに一言送る…"><button class="act" id="saysend" type="submit">送信</button></form><button id="b">画面を点けたままにする</button><button id="a">読み聞かせの音を iPad で鳴らす</button>
<script>
const k=new URLSearchParams(location.search).get("k")||"";const v=document.getElementById("v");
let ok=false;v.onload=()=>{ok=true};v.src="stream?k="+k;
// MJPEG が出ないブラウザは 1 枚ずつ取る
setTimeout(()=>{if(ok)return;const next=()=>{const i=new Image();i.onload=()=>{v.src=i.src;setTimeout(next,50)};i.onerror=()=>setTimeout(next,1000);i.src="frame.jpg?k="+k+"&t="+Date.now()};next()},4000);
// 止まったらつなぎ直す（Mac を起動し直したときなど）
v.onerror=()=>setTimeout(()=>{v.src="stream?k="+k+"&t="+Date.now()},2000);
const b=document.getElementById("b");
b.onclick=async()=>{try{await navigator.wakeLock.request("screen");b.remove()}catch(e){b.textContent="点けたままにできない（iPad の自動ロックを切ってください）"}};
// r104: 読み聞かせの声（押したあとだけ鳴らせる。Safari の決まり）
const a=document.getElementById("a");let ac=null,at=0,np=0,src=[];
// r105: 頁の中の失敗を本体の記録へ（中身は短い説明だけ）
const say=(m)=>{fetch("audio-log?k="+k+"&m="+encodeURIComponent(String(m).slice(0,200))).catch(()=>{})};
// r160: 途切れ印（周波数 0xFFFFFFFF）が来たら、今並べている声をすぐ止める
const cut=()=>{for(const x of src){try{x.stop()}catch(e){}}src=[];at=0};
const play=(rate,pcm)=>{const f=new Float32Array(pcm.length);for(let i=0;i<pcm.length;i++)f[i]=pcm[i]/32768;
const bf=ac.createBuffer(1,f.length,rate);bf.getChannelData(0).set(f);const n=ac.createBufferSource();n.buffer=bf;n.connect(ac.destination);
const t=Math.max(at,ac.currentTime+0.15);n.start(t);at=t+bf.duration;src.push(n);n.onended=()=>{src=src.filter(x=>x!==n)};if(np++===0)say("鳴らし始め state="+ac.state+" rate="+ac.sampleRate+"/"+rate)};
const listen=async()=>{try{const r=await fetch("audio?k="+k+"&t="+Date.now(),{cache:"no-store"});const rd=r.body.getReader();let buf=new Uint8Array(0);
a.textContent="🔈 読み聞かせの音は iPad から";
for(;;){const {value,done}=await rd.read();if(done)break;const nb=new Uint8Array(buf.length+value.length);nb.set(buf);nb.set(value,buf.length);buf=nb;
for(;;){if(buf.length<8)break;const dv=new DataView(buf.buffer,buf.byteOffset,buf.length);const rate=dv.getUint32(0,true),n=dv.getUint32(4,true);
if(buf.length<8+n*2)break;if(rate===0xFFFFFFFF){cut()}else if(n>0&&rate>0){play(rate,new Int16Array(buf.slice(8,8+n*2).buffer))}buf=buf.slice(8+n*2)}}say("流れが終わった played="+np)}catch(e){say("失敗 "+(e&&e.name)+": "+(e&&e.message)+" played="+np+" state="+(ac&&ac.state))}
a.textContent="音がつながっていない（つなぎ直す）";setTimeout(listen,2000)};
a.onclick=()=>{if(ac)return;try{if(navigator.audioSession)navigator.audioSession.type="playback"}catch(e){}ac=new (window.AudioContext||window.webkitAudioContext)();ac.resume();
const s=ac.createBufferSource();s.buffer=ac.createBuffer(1,1,22050);s.connect(ac.destination);s.start(0);listen()};
document.addEventListener("visibilitychange",()=>{if(ac&&document.visibilityState==="visible")ac.resume()});
let tp=null,t0=0,toff=false;
const rel=(e)=>{const r=v.getBoundingClientRect(),nw=v.naturalWidth||r.width,nh=v.naturalHeight||r.height,sc=Math.min(r.width/nw,r.height/nh),w=nw*sc,h=nh*sc;return[(e.clientX-r.left-(r.width-w)/2)/w,(e.clientY-r.top-(r.height-h)/2)/h]};
const tadd=(e)=>{if(!tp||tp.length>=256)return;const[x,y]=rel(e);if(x<0||x>1||y<0||y>1)return;tp.push(x.toFixed(3)+","+y.toFixed(3)+","+Math.max(0,Math.round(e.timeStamp-t0)))};
v.addEventListener("pointerdown",e=>{if(toff)return;try{v.setPointerCapture(e.pointerId)}catch(x){}tp=[];t0=e.timeStamp;tadd(e)});
for(const n of ["touchmove","gesturestart","gesturechange"])document.addEventListener(n,e=>{if(e.target===v)e.preventDefault()},{passive:false});
v.addEventListener("dragstart",e=>e.preventDefault());
v.addEventListener("contextmenu",e=>e.preventDefault());
v.addEventListener("pointermove",tadd);
v.addEventListener("pointercancel",()=>{tp=null});
v.addEventListener("pointerup",e=>{if(!tp)return;tadd(e);const b=tp.join(";");tp=null;if(!b)return;fetch("touch?k="+k,{method:"POST",body:b}).then(r=>{if(r.status===404)toff=true}).catch(()=>{})});

const st=document.getElementById("st");const mb=document.getElementById("mute");const wb=document.getElementById("watch");const lmem=document.getElementById("lmem");const lsto=document.getElementById("lsto");const saybox=document.getElementById("saybox");const sayin=document.getElementById("sayin");const saybtn=document.getElementById("saybtn");
let hudT=null;const wakeHud=()=>{document.body.classList.remove("hud-dim");clearTimeout(hudT);hudT=setTimeout(()=>{if(!saybox.classList.contains("open"))document.body.classList.add("hud-dim")},6000)};
wakeHud();document.addEventListener("pointerdown",wakeHud,{passive:true});
const flash=(el)=>{if(!el)return;el.classList.add("ok");setTimeout(()=>el.classList.remove("ok"),700)};
const pollSt=()=>{fetch("status?k="+k).then(r=>r.ok?r.json():null).then(d=>{if(!d)return;const ps=[];if(d.luna)ps.push("ルナ: "+d.luna);if(d.cat)ps.push("こむぎ: "+d.cat);if(d.pomo)ps.push(d.pomo);if(d.watch)ps.push(d.watch);if(ps.length){st.textContent=ps.join(" / ");st.style.opacity="1"}else{st.style.opacity="0"}if(mb){mb.textContent=d.muted?"ミュート中":"ミュート";mb.classList.toggle("on",!!d.muted)}if(wb){if(d.watch){wb.style.display="";wb.textContent=d.watch_paused?"見守り再開":"見守り停止";wb.classList.toggle("on",!!d.watch_paused)}else{wb.style.display="none"}}if(lmem){lmem.style.display=d.has_memory?"":"none";if(d.has_memory)lmem.href="memory?k="+k}if(lsto){lsto.style.display=d.has_stories?"":"none";if(d.has_stories)lsto.href="stories"+(k?"?k="+k:"")}}).catch(()=>{})};
pollSt();setInterval(pollSt,3000);
const act=(n,el)=>{wakeHud();flash(el);fetch("action?do="+n+"&k="+k,{method:"POST"}).then(()=>setTimeout(pollSt,300)).catch(()=>{})};
document.getElementById("talk").onclick=(e)=>act("talk",e.currentTarget);
document.getElementById("look").onclick=(e)=>act("look",e.currentTarget);
document.getElementById("play").onclick=(e)=>act("play",e.currentTarget);
document.getElementById("pomo").onclick=(e)=>act("pomo",e.currentTarget);
wb.onclick=(e)=>act("watch",e.currentTarget);
mb.onclick=(e)=>act("mute",e.currentTarget);
saybtn.onclick=()=>{wakeHud();const open=saybox.classList.toggle("open");if(open){setTimeout(()=>sayin.focus(),50)}};
saybox.onsubmit=(e)=>{e.preventDefault();wakeHud();const txt=sayin.value.trim();if(!txt)return;fetch("say?k="+k,{method:"POST",headers:{"Content-Type":"text/plain;charset=utf-8"},body:txt}).then(r=>{if(r.ok){sayin.value="";saybox.classList.remove("open");flash(saybtn);setTimeout(pollSt,300)}}).catch(()=>{})};
</script></body></html>"##;

fn serve(
    s: TcpStream,
    shared: &Arc<(Mutex<Shared>, Condvar)>,
    viewers: &Arc<AtomicUsize>,
    token: &str,
    audio: &AudioShared,
    listeners: &Arc<AtomicUsize>,
    (stories, script, memory, touch, status, actions): (
        Option<&Path>,
        Option<&crate::script_read::Remote>,
        Option<&crate::memory::page::Remote>,
        &TouchQ,
        &StatusCell,
        &ActionQ,
    ),
) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut r = BufReader::new(s.try_clone()?);
    let mut first = String::new();
    r.read_line(&mut first)?;
    // 残りの頭は読み捨てる（r113: 中身の長さだけ見る）
    let mut l = String::new();
    let mut body_len: Option<usize> = None;
    while r.read_line(&mut l)? > 2 {
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                body_len = v.trim().parse().ok();
            }
        }
        l.clear();
    }
    // r113: POST は台本を置くときだけ（道は GET と同じに読む）
    let post = first.starts_with("POST ");
    if post {
        first = first.replacen("POST ", "GET ", 1);
    }
    let mut s = s;
    let peer = s
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_default();
    let path_only = first
        .split_whitespace()
        .nth(1)
        .map(|t| t.split('?').next().unwrap_or(""))
        .unwrap_or("")
        .to_string();
    // 頼みの記録（道と相手だけ。合言葉は書かない）。companion の画面の分（logs/app-live-*.out）に出る
    eprintln!("[web-view] {peer} {path_only}");
    let Some((path, k)) = parse_request(&first) else {
        return s.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
    };
    if token.is_empty() {
        if !s.peer_addr().is_ok_and(|a| home_ip(a.ip())) {
            eprintln!("[web-view] {peer} 家の外の IP なので断った");
            return s.write_all(
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    } else if !k.as_deref().is_some_and(|k| same(k, token)) {
        // 中身は書かず、長さと、正しいものの頭と合っている字数だけ（貼り付けの切れ・余計な字を見分ける）
        let (len, head) = k.as_deref().map_or((0, 0), |k| {
            (
                k.len(),
                k.bytes()
                    .zip(token.bytes())
                    .take_while(|(a, b)| a == b)
                    .count(),
            )
        });
        eprintln!(
            "[web-view] {peer} 合言葉が{}（長さ {len}、頭から {head} 字まで合う。正しい長さ {}）",
            if k.is_some() { "違う" } else { "無い" },
            token.len()
        );
        let body = "<!doctype html><meta charset=utf-8><p style=\"font:20px sans-serif;padding:24px\">合言葉が違うか、ありません。Mac の web-view-url.txt の URL を、?k= から後ろも含めてそのまま開いてください。</p>";
        let head = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes())?;
        return s.write_all(body.as_bytes());
    }
    // r159: 読み上げの頼みは POST だけ
    let play_post = matches!(
        path.as_str(),
        "/stories/play" | "/stories/stop" | "/stories/pause" | "/stories/resume"
    );
    if path == "/touch" {
        return touch_req(&mut s, &mut r, post, body_len, touch);
    }
    if path == "/status" {
        if post {
            return s.write_all(
                b"HTTP/1.1 405 Method Not Allowed
Content-Length: 0
Connection: close

",
            );
        }
        let body = status.lock().map(|g| g.clone()).unwrap_or_else(|_| "{}".into());
        return reply(&mut s, "200 OK", "application/json", body.as_bytes());
    }
    if path == "/action" {
        if !post {
            return s.write_all(
                b"HTTP/1.1 405 Method Not Allowed
Content-Length: 0
Connection: close

",
            );
        }
        let act = match query(&first, "do").as_deref() {
            Some("play") => Some(WebAction::Play),
            Some("pomo") => Some(WebAction::TogglePomo),
            Some("talk") => Some(WebAction::Talk),
            Some("mute") => Some(WebAction::ToggleMute),
            Some("look") => Some(WebAction::Look),
            Some("watch") => Some(WebAction::ToggleWatch),
            _ => None,
        };
        let Some(act) = act else {
            return reply(&mut s, "400 Bad Request", "text/plain", b"unknown action");
        };
        let mut q = actions.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() < ACTION_KEEP {
            q.push_back(act);
        }
        return s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
    }
    if path == "/say" {
        return say_req(&mut s, &mut r, post, body_len, actions);
    }
    if post && path != "/stories/put" && path != "/stories/delete" && !play_post && path != "/memory/forget" {
        return s.write_all(
            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
    if play_post || path == "/stories/status" {
        return script_req(&mut s, &peer, &first, &path, post, token, script);
    }
    if path == "/memory" || path.starts_with("/memory/") {
        return memory_req(&mut s, &peer, &first, &path, post, token, memory);
    }
    match path.as_str() {
        "/stories" | "/stories/list" | "/stories/put" | "/stories/delete" => {
            let Some(dir) = stories else {
                return reply(
                    &mut s,
                    "404 Not Found",
                    "text/plain",
                    "おやすみモードの置き場がありません（--story と --story-dir）".as_bytes(),
                );
            };
            match path.as_str() {
                "/stories" => reply(
                    &mut s,
                    "200 OK",
                    "text/html",
                    crate::story_drop::PAGE.as_bytes(),
                ),
                "/stories/list" => {
                    let j = crate::story_drop::list_json(&crate::story_drop::list(dir));
                    reply(&mut s, "200 OK", "application/json", j.as_bytes())
                }
                "/stories/delete" => {
                    if !post {
                        return s.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    let name = pct_decode(&query(&first, "name").unwrap_or_default());
                    match crate::story_drop::remove(dir, &name) {
                        Ok(_) => {
                            // 名前は書かない
                            eprintln!("[web-view] {peer} 台本を消した");
                            reply(&mut s, "200 OK", "text/plain", "ok".as_bytes())
                        }
                        Err(e) => {
                            eprintln!("[web-view] {peer} 台本を消せなかった: {e:?}");
                            reply(&mut s, e.status(), "text/plain", e.message().as_bytes())
                        }
                    }
                }
                _ => {
                    if !post {
                        return s.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    let n = body_len.unwrap_or(0);
                    if n > crate::story_drop::MAX_BYTES {
                        let e = crate::story_drop::PutErr::TooBig;
                        return reply(&mut s, e.status(), "text/plain", e.message().as_bytes());
                    }
                    let mut body = vec![0u8; n];
                    std::io::Read::read_exact(&mut r, &mut body)?;
                    let name = pct_decode(&query(&first, "name").unwrap_or_default());
                    let replace = query(&first, "replace").as_deref() == Some("1");
                    match crate::story_drop::put(dir, &name, &body, replace) {
                        Ok((_, replaced)) => {
                            // 名前・中身は書かない
                            eprintln!(
                                "[web-view] {peer} 台本を置いた（{n} バイト{}）",
                                if replaced { "、置き換え" } else { "" }
                            );
                            reply(&mut s, "200 OK", "text/plain", "ok".as_bytes())
                        }
                        Err(e) => {
                            eprintln!("[web-view] {peer} 台本を置けなかった: {e:?}");
                            reply(&mut s, e.status(), "text/plain", e.message().as_bytes())
                        }
                    }
                }
            }
        }
        "/" => {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                PAGE.len()
            );
            s.write_all(head.as_bytes())?;
            s.write_all(PAGE.as_bytes())
        }
        "/frame.jpg" => {
            viewers.fetch_add(1, Ordering::Relaxed);
            let j = wait_jpeg(shared, 0);
            viewers.fetch_sub(1, Ordering::Relaxed);
            let Some((j, _)) = j else {
                return s.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                j.len()
            );
            s.write_all(head.as_bytes())?;
            s.write_all(&j)
        }
        "/stream" => {
            s.set_write_timeout(Some(Duration::from_secs(10)))?;
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
            viewers.fetch_add(1, Ordering::Relaxed);
            let mut seen = 0u64;
            let out: std::io::Result<()> = (|| loop {
                let Some((j, seq)) = wait_jpeg(shared, seen) else {
                    continue;
                };
                seen = seq;
                let head = format!(
                    "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    j.len()
                );
                s.write_all(head.as_bytes())?;
                s.write_all(&j)?;
                s.write_all(b"\r\n")?;
            })();
            viewers.fetch_sub(1, Ordering::Relaxed);
            eprintln!(
                "[web-view] {peer} /stream 終わり: {:?}",
                out.as_ref().err().map(|e| e.kind())
            );
            out
        }
        // r105: 頁の中の失敗の知らせ（短い説明だけを記録へ。字は % のまま・制御文字は落とす・300 字まで）
        "/audio-log" => {
            let m: String = first
                .split_whitespace()
                .nth(1)
                .and_then(|t| t.split_once('?'))
                .and_then(|(_, q)| q.split('&').find_map(|kv| kv.strip_prefix("m=")))
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_control())
                .take(300)
                .collect();
            eprintln!("[web-view] {peer} 頁から: {}", pct_decode(&m));
            s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        }
        "/audio" => {
            s.set_write_timeout(Some(Duration::from_secs(10)))?;
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
            // つないだ時から先だけ（前の声は流さない）
            let mut seen = audio.0.lock().unwrap().seq;
            listeners.fetch_add(1, Ordering::Relaxed);
            eprintln!("[web-view] {peer} /audio 始め");
            let out: std::io::Result<()> = (|| loop {
                let (chunks, seq) = wait_audio(audio, seen);
                seen = seq;
                if chunks.is_empty() {
                    s.write_all(&audio_frame(0, &[]))?;
                }
                for (r, c) in chunks {
                    s.write_all(&audio_frame(r, &c))?;
                }
                s.flush()?;
            })();
            listeners.fetch_sub(1, Ordering::Relaxed);
            eprintln!(
                "[web-view] {peer} /audio 終わり: {:?}",
                out.as_ref().err().map(|e| e.kind())
            );
            out
        }
        _ => {
            s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        }
    }
}

fn touch_req(
    s: &mut TcpStream,
    r: &mut BufReader<TcpStream>,
    post: bool,
    body_len: Option<usize>,
    touch: &TouchQ,
) -> std::io::Result<()> {
    let n = body_len.unwrap_or(0);
    if n > TOUCH_BODY_MAX {
        return s.write_all(b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
    let mut body = vec![0u8; n];
    std::io::Read::read_exact(r, &mut body)?;
    if !touch.0.load(Ordering::Relaxed) {
        return reply(s, "404 Not Found", "text/plain", "なでる・つつくはオフです（--touch）".as_bytes());
    }
    if !post {
        return s.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
    let st = crate::touch::parse_points(&String::from_utf8_lossy(&body));
    let wt = WebTouch {
        gesture: st.finish(),
        stroke: st.is_stroke(),
        pos: st.start_pos(),
    };
    if wt.gesture.is_some() || wt.stroke {
        let mut q = touch.1.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() < TOUCH_KEEP {
            q.push_back(wt);
        }
    }
    s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
}

fn say_req(
    s: &mut TcpStream,
    r: &mut BufReader<TcpStream>,
    post: bool,
    body_len: Option<usize>,
    actions: &ActionQ,
) -> std::io::Result<()> {
    if !post {
        return s.write_all(
            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
    let n = body_len.unwrap_or(0);
    if n > SAY_BODY_MAX {
        return s.write_all(
            b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
    let mut body = vec![0u8; n];
    std::io::Read::read_exact(r, &mut body)?;
    let raw = String::from_utf8_lossy(&body);
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let text: String = cleaned.trim().chars().take(SAY_MAX_CHARS).collect();
    let text = text.trim().to_string();
    if text.is_empty() {
        return reply(s, "400 Bad Request", "text/plain", b"empty text");
    }
    let mut q = actions.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= ACTION_KEEP {
        return reply(s, "503 Service Unavailable", "text/plain", b"queue full");
    }
    q.push_back(WebAction::Say(text));
    s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
}

/// r159: 読み上げの頼み（`/stories/play` など）と様子（`/stories/status`）。合言葉は確かめ済み
fn script_req(
    s: &mut TcpStream,
    peer: &str,
    first: &str,
    path: &str,
    post: bool,
    token: &str,
    script: Option<&crate::script_read::Remote>,
) -> std::io::Result<()> {
    use crate::script_read::{Cmd, PlayErr};
    let Some(r) = script else {
        // 既定オフ（--script-read が無い）
        return reply(
            s,
            "404 Not Found",
            "text/plain",
            "読み上げはオフです（--script-read）".as_bytes(),
        );
    };
    if token.is_empty() {
        // 本体が --web-view-token off では始めないが、念のため
        return reply(
            s,
            "403 Forbidden",
            "text/plain",
            "読み上げには合言葉が要ります".as_bytes(),
        );
    }
    if path == "/stories/status" {
        if post {
            return s.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
        return reply(s, "200 OK", "application/json", r.status_json().as_bytes());
    }
    if !post {
        return s.write_all(
            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
    let res = match path {
        "/stories/play" => r.play(&pct_decode(&query(first, "name").unwrap_or_default())),
        "/stories/stop" => r.push(Cmd::Stop),
        "/stories/pause" => r.push(Cmd::Pause),
        _ => r.push(Cmd::Resume),
    };
    // 名前は書かない
    eprintln!(
        "[web-view] {peer} 読み上げの頼み（r159）{path}: {}",
        match &res {
            Ok(()) => "受けた",
            Err(PlayErr::BadName(_)) => "名前が使えない",
            Err(PlayErr::NotFound) => "無いファイル",
            Err(PlayErr::Busy) => "頼みがたまっている",
        }
    );
    match res {
        Ok(()) => reply(s, "200 OK", "application/json", r.status_json().as_bytes()),
        Err(PlayErr::BadName(m)) => reply(s, "400 Bad Request", "text/plain", m.as_bytes()),
        Err(PlayErr::NotFound) => reply(
            s,
            "404 Not Found",
            "text/plain",
            "そのファイルは置き場にありません".as_bytes(),
        ),
        Err(PlayErr::Busy) => reply(
            s,
            "503 Service Unavailable",
            "text/plain",
            "頼みがたまっています".as_bytes(),
        ),
    }
}

fn memory_req(
    s: &mut TcpStream,
    peer: &str,
    first: &str,
    path: &str,
    post: bool,
    token: &str,
    memory: Option<&crate::memory::page::Remote>,
) -> std::io::Result<()> {
    use crate::memory::page::{parse_target, Ask, PAGE};
    let Some(m) = memory else {
        return reply(
            s,
            "404 Not Found",
            "text/plain",
            "記憶の頁はオフです（--web-view-memory）".as_bytes(),
        );
    };
    if token.is_empty() {
        return reply(
            s,
            "403 Forbidden",
            "text/plain",
            "記憶の頁には合言葉が要ります".as_bytes(),
        );
    }
    let ask = match (path, post) {
        ("/memory", false) => return reply(s, "200 OK", "text/html", PAGE.as_bytes()),
        ("/memory/list", false) => Ask::List,
        ("/memory/diary", false) => Ask::Diary(pct_decode(&query(first, "date").unwrap_or_default())),
        ("/memory/forget", true) => {
            let kind = query(first, "kind").unwrap_or_default();
            let q = |k: &str| query(first, k).map(|v| pct_decode(&v));
            let Some(t) = parse_target(&kind, &q) else {
                return reply(s, "400 Bad Request", "text/plain", "頼みの形が違います".as_bytes());
            };
            Ask::Forget(t)
        }
        ("/memory/list" | "/memory/diary" | "/memory", true) | ("/memory/forget", false) => {
            return s.write_all(
                b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
        }
        _ => {
            return s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        }
    };
    let forget = matches!(ask, Ask::Forget(_));
    let r = m.ask(ask);
    if forget {
        eprintln!("[web-view] {peer} 記憶を忘れさせる頼み: {}", r.status);
    }
    let ty = if r.json { "application/json" } else { "text/plain" };
    reply(s, r.status, ty, r.body.as_bytes())
}

/// r113: 頼みの 1 行目の `?` から後ろの `key=` の値（% のまま）
fn query(first: &str, key: &str) -> Option<String> {
    let q = first.split_whitespace().nth(1)?.split_once('?')?.1;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| v.replace('+', " "))
    })
}

/// r113: 短い返事（中身つき）
fn reply(s: &mut TcpStream, status: &str, ty: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ty}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes())?;
    s.write_all(body)
}

/// `seen` より新しい JPEG を待つ（5 秒まで）
fn wait_jpeg(shared: &Arc<(Mutex<Shared>, Condvar)>, seen: u64) -> Option<(Arc<Vec<u8>>, u64)> {
    let (lock, cv) = &**shared;
    let g = lock.lock().unwrap();
    let (g, _) = cv
        .wait_timeout_while(g, Duration::from_secs(5), |g| {
            g.jpeg_seq <= seen || g.jpeg.is_none()
        })
        .unwrap();
    g.jpeg
        .clone()
        .filter(|_| g.jpeg_seq > seen)
        .map(|j| (j, g.jpeg_seq))
}

/// 0RGB（u32）の絵を JPEG に（Mac の ImageIO。品質 0〜1）。Mac のほかでは None
pub fn encode_jpeg(px: &[u32], w: usize, h: usize, quality: f64) -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    {
        mac::jpeg(px, w, h, quality)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (px, w, h, quality);
        None
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    type Ref = *const c_void;
    #[repr(C)]
    struct CallBacks([u8; 0]);
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDataCreateMutable(a: Ref, cap: isize) -> Ref;
        fn CFDataGetBytePtr(d: Ref) -> *const u8;
        fn CFDataGetLength(d: Ref) -> isize;
        fn CFStringCreateWithCString(a: Ref, s: *const u8, enc: u32) -> Ref;
        fn CFNumberCreate(a: Ref, ty: isize, v: *const c_void) -> Ref;
        fn CFDictionaryCreate(
            a: Ref,
            k: *const Ref,
            v: *const Ref,
            n: isize,
            kc: *const CallBacks,
            vc: *const CallBacks,
        ) -> Ref;
        fn CFRelease(r: Ref);
        static kCFTypeDictionaryKeyCallBacks: CallBacks;
        static kCFTypeDictionaryValueCallBacks: CallBacks;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> Ref;
        fn CGBitmapContextCreate(
            d: *mut c_void,
            w: usize,
            h: usize,
            bpc: usize,
            bpr: usize,
            cs: Ref,
            info: u32,
        ) -> Ref;
        fn CGBitmapContextCreateImage(c: Ref) -> Ref;
    }
    #[link(name = "ImageIO", kind = "framework")]
    extern "C" {
        fn CGImageDestinationCreateWithData(d: Ref, ty: Ref, n: usize, o: Ref) -> Ref;
        fn CGImageDestinationAddImage(d: Ref, img: Ref, props: Ref);
        fn CGImageDestinationFinalize(d: Ref) -> bool;
        static kCGImageDestinationLossyCompressionQuality: Ref;
    }
    const UTF8: u32 = 0x0800_0100;
    const FLOAT64: isize = 6;
    // kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Little（0RGB の u32 をそのまま読む）
    const INFO: u32 = 6 | (2 << 12);

    pub fn jpeg(px: &[u32], w: usize, h: usize, quality: f64) -> Option<Vec<u8>> {
        if w == 0 || h == 0 || px.len() < w * h {
            return None;
        }
        let mut px = px[..w * h].to_vec();
        // SAFETY: どれも CoreFoundation / CoreGraphics / ImageIO の決まりどおりに作り、作ったものは最後に放す。
        // 絵の領域 px はこの関数の中で生きている
        unsafe {
            let cs = CGColorSpaceCreateDeviceRGB();
            let ctx =
                CGBitmapContextCreate(px.as_mut_ptr() as *mut c_void, w, h, 8, w * 4, cs, INFO);
            CFRelease(cs);
            if ctx.is_null() {
                return None;
            }
            let img = CGBitmapContextCreateImage(ctx);
            CFRelease(ctx);
            if img.is_null() {
                return None;
            }
            let data = CFDataCreateMutable(std::ptr::null(), 0);
            let ty = CFStringCreateWithCString(
                std::ptr::null(),
                c"public.jpeg".as_ptr() as *const u8,
                UTF8,
            );
            let dst = CGImageDestinationCreateWithData(data, ty, 1, std::ptr::null());
            CFRelease(ty);
            let mut out = None;
            if !dst.is_null() {
                let q = quality.clamp(0.1, 1.0);
                let num =
                    CFNumberCreate(std::ptr::null(), FLOAT64, &q as *const f64 as *const c_void);
                let keys = [kCGImageDestinationLossyCompressionQuality];
                let vals = [num];
                let props = CFDictionaryCreate(
                    std::ptr::null(),
                    keys.as_ptr(),
                    vals.as_ptr(),
                    1,
                    &kCFTypeDictionaryKeyCallBacks,
                    &kCFTypeDictionaryValueCallBacks,
                );
                CFRelease(num);
                CGImageDestinationAddImage(dst, img, props);
                CFRelease(props);
                if CGImageDestinationFinalize(dst) {
                    let n = CFDataGetLength(data) as usize;
                    out = Some(std::slice::from_raw_parts(CFDataGetBytePtr(data), n).to_vec());
                }
                CFRelease(dst);
            }
            CFRelease(data);
            CFRelease(img);
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_token() {
        assert_eq!(
            parse_request("GET /stream?k=abc&t=1 HTTP/1.1\r\n"),
            Some(("/stream".into(), Some("abc".into())))
        );
        assert_eq!(parse_request("GET / HTTP/1.1"), Some(("/".into(), None)));
        assert_eq!(parse_request("POST / HTTP/1.1"), None);
        assert!(same("abcd", "abcd") && !same("abcd", "abce") && !same("abc", "abcd"));
        for (ip, home) in [
            ("192.168.1.17", true),
            ("10.0.0.2", true),
            ("172.20.1.1", true),
            ("127.0.0.1", true),
            ("8.8.8.8", false),
            ("::1", true),
            ("fe80::1", true),
            ("2001:db8::1", false),
            ("::ffff:192.168.1.2", true),
        ] {
            assert_eq!(home_ip(ip.parse().unwrap()), home, "{ip}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn makes_a_jpeg() {
        let (w, h) = (64, 48);
        let px: Vec<u32> = (0..w * h)
            .map(|i| if i % w < 32 { 0x00ff0000 } else { 0x000000ff })
            .collect();
        let j = encode_jpeg(&px, w, h, 0.7).expect("JPEG");
        assert_eq!(&j[..2], &[0xff, 0xd8], "JPEG の始まり");
        assert_eq!(&j[j.len() - 2..], &[0xff, 0xd9], "JPEG の終わり");
    }

    #[test]
    fn serves_only_with_token() {
        let dir = std::env::temp_dir().join(format!("dc-webview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tf = dir.join("token");
        let (mut v, tok) = WebView::start("127.0.0.1:0", 20, 0.7, &tf, None, None, None)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(tok.len(), 32);
        assert_eq!(super::token(&tf).unwrap(), tok, "2 回目は同じ合言葉");
        let get = |path: &str| -> Vec<u8> {
            let mut c = TcpStream::connect(v.addr).unwrap();
            write!(c, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut o = Vec::new();
            std::io::Read::read_to_end(&mut c, &mut o).unwrap();
            o
        };
        assert!(get("/").starts_with(b"HTTP/1.1 403"));
        assert!(get("/?k=0000").starts_with(b"HTTP/1.1 403"));
        let page = get(&format!("/?k={tok}"));
        assert!(
            page.starts_with(b"HTTP/1.1 200")
                && String::from_utf8_lossy(&page).contains("stream?k=")
        );
        assert!(get(&format!("/nope?k={tok}")).starts_with(b"HTTP/1.1 404"));
        #[cfg(target_os = "macos")]
        {
            // 1 枚を頼みながら絵を渡し続ける
            let addr = v.addr;
            let tok2 = tok.clone();
            let h = std::thread::spawn(move || {
                let mut c = TcpStream::connect(addr).unwrap();
                write!(c, "GET /frame.jpg?k={tok2} HTTP/1.1\r\n\r\n").unwrap();
                let mut o = Vec::new();
                std::io::Read::read_to_end(&mut c, &mut o).unwrap();
                o
            });
            let t = Instant::now();
            while !h.is_finished() && t.elapsed() < Duration::from_secs(5) {
                v.offer(&[0x00336699; 16 * 16], 16, 16);
                std::thread::sleep(Duration::from_millis(20));
            }
            let o = h.join().unwrap();
            assert!(
                o.starts_with(b"HTTP/1.1 200")
                    && String::from_utf8_lossy(&o).contains("image/jpeg")
            );
            assert_eq!(v.viewers(), 0);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r113_stories_can_be_put_from_the_browser() {
        let dir = std::env::temp_dir().join(format!("dc-webview-st-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = dir.join("stories");
        std::fs::create_dir_all(&st).unwrap();
        let (v, tok) = WebView::start(
            "127.0.0.1:0",
            5,
            0.7,
            &dir.join("token"),
            Some(st.clone()),
            None,
            None,
        )
        .unwrap();
        let ask = |req: Vec<u8>| -> String {
            let mut c = TcpStream::connect(v.addr).unwrap();
            c.write_all(&req).unwrap();
            let mut o = Vec::new();
            std::io::Read::read_to_end(&mut c, &mut o).unwrap();
            String::from_utf8_lossy(&o).into_owned()
        };
        let get = |p: &str| ask(format!("GET {p} HTTP/1.1\r\nHost: x\r\n\r\n").into_bytes());
        let post = |p: &str, body: &[u8]| {
            let mut r = format!(
                "POST {p} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .into_bytes();
            r.extend_from_slice(body);
            ask(r)
        };
        assert!(get(&format!("/stories?k={tok}")).contains("台本を置く"));
        assert!(get("/stories").starts_with("HTTP/1.1 403"), "合言葉が要る");
        // 「森の話.md」を % で
        let name = "%E6%A3%AE%E3%81%AE%E8%A9%B1.md";
        let r = post(
            &format!("/stories/put?k={tok}&name={name}"),
            "むかしむかし。".as_bytes(),
        );
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert_eq!(
            std::fs::read_to_string(st.join("森の話.md")).unwrap(),
            "むかしむかし。"
        );
        let r = post(
            &format!("/stories/put?k={tok}&name={name}"),
            "べつの話。".as_bytes(),
        );
        assert!(r.starts_with("HTTP/1.1 409"), "{r}");
        let r = post(
            &format!("/stories/put?k={tok}&name={name}&replace=1"),
            "べつの話。".as_bytes(),
        );
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert_eq!(
            std::fs::read_to_string(st.join("森の話.md")).unwrap(),
            "べつの話。"
        );
        let r = post(&format!("/stories/put?k={tok}&name=..%2Fx.md"), b"x");
        assert!(r.starts_with("HTTP/1.1 400"), "{r}");
        assert!(!dir.join("x.md").exists());
        assert!(post("/stories/put?name=a.md", b"x").starts_with("HTTP/1.1 403"));
        assert!(post(&format!("/?k={tok}"), b"x").starts_with("HTTP/1.1 405"));
        assert!(get(&format!("/stories/put?k={tok}&name=a.md")).starts_with("HTTP/1.1 405"));
        let l = get(&format!("/stories/list?k={tok}"));
        assert!(
            l.contains(r#"{"files":[{"name":"森の話.md","bytes":15}]}"#),
            "{l}"
        );
        // 消す: POST だけ・合言葉が要る・無いものは 404・外の名前は 400
        assert!(get(&format!("/stories/delete?k={tok}&name={name}")).starts_with("HTTP/1.1 405"));
        assert!(post(&format!("/stories/delete?name={name}"), b"").starts_with("HTTP/1.1 403"));
        assert!(st.join("森の話.md").exists());
        let r = post(&format!("/stories/delete?k={tok}&name=..%2Ftoken"), b"");
        assert!(r.starts_with("HTTP/1.1 400"), "{r}");
        assert!(dir.join("token").exists());
        let r = post(&format!("/stories/delete?k={tok}&name={name}"), b"");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(!st.join("森の話.md").exists());
        let r = post(&format!("/stories/delete?k={tok}&name={name}"), b"");
        assert!(r.starts_with("HTTP/1.1 404"), "{r}");
        assert!(get(&format!("/stories?k={tok}")).contains("stories/delete"));
        // 置き場が無ければ 404
        let (v2, tok2) =
            WebView::start("127.0.0.1:0", 5, 0.7, &dir.join("token"), None, None, None).unwrap();
        let mut c = TcpStream::connect(v2.addr).unwrap();
        write!(c, "GET /stories?k={tok2} HTTP/1.1\r\n\r\n").unwrap();
        let mut o = Vec::new();
        std::io::Read::read_to_end(&mut c, &mut o).unwrap();
        assert!(o.starts_with(b"HTTP/1.1 404"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn ask(addr: std::net::SocketAddr, method: &str, p: &str) -> String {
        let mut c = TcpStream::connect(addr).unwrap();
        write!(
            c,
            "{method} {p} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n"
        )
        .unwrap();
        let mut o = Vec::new();
        std::io::Read::read_to_end(&mut c, &mut o).unwrap();
        String::from_utf8_lossy(&o).into_owned()
    }

    fn send(addr: std::net::SocketAddr, method: &str, p: &str, body: &[u8]) -> String {
        let mut c = TcpStream::connect(addr).unwrap();
        write!(
            c,
            "{method} {p} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .unwrap();
        c.write_all(body).unwrap();
        let mut o = Vec::new();
        std::io::Read::read_to_end(&mut c, &mut o).unwrap();
        String::from_utf8_lossy(&o).into_owned()
    }

    #[test]
    fn page_keeps_still_while_stroking() {
        for w in [
            "touch-action:none",
            "overscroll-behavior:none",
            "draggable=\"false\"",
            "-webkit-user-drag:none",
            "{passive:false}",
            "setPointerCapture",
        ] {
            assert!(PAGE.contains(w), "{w}");
        }
    }

    #[test]
    fn touch_endpoint_is_off_by_default_and_queues_gestures() {
        let dir = std::env::temp_dir().join(format!("dc-webview-touch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (v, tok) =
            WebView::start("127.0.0.1:0", 5, 0.7, &dir.join("token"), None, None, None).unwrap();
        let a = v.addr;
        let pat = b"0.5,0.2,0;0.56,0.2,40;0.5,0.2,80;0.44,0.2,120;0.5,0.2,160;0.56,0.2,200";
        let tap = b"0.5,0.6,0;0.5,0.6,80";
        assert!(send(a, "POST", &format!("/touch?k={tok}"), pat).starts_with("HTTP/1.1 404"));
        assert!(v.take_touches().is_empty());
        v.set_touch(true);
        assert!(send(a, "POST", "/touch", pat).starts_with("HTTP/1.1 403"), "合言葉が要る");
        assert!(send(a, "GET", &format!("/touch?k={tok}"), b"").starts_with("HTTP/1.1 405"));
        assert!(send(a, "POST", &format!("/touch?k={tok}"), pat).starts_with("HTTP/1.1 204"));
        assert!(send(a, "POST", &format!("/touch?k={tok}"), tap).starts_with("HTTP/1.1 204"));
        assert!(send(a, "POST", &format!("/touch?k={tok}"), b"0.5,0.6,0;0.9,0.9,900").starts_with("HTTP/1.1 204"));
        let mut c = TcpStream::connect(a).unwrap();
        write!(c, "POST /touch?k={tok} HTTP/1.1\r\nContent-Length: {}\r\n\r\n", TOUCH_BODY_MAX + 1).unwrap();
        let mut o = Vec::new();
        std::io::Read::read_to_end(&mut c, &mut o).unwrap();
        assert!(o.starts_with(b"HTTP/1.1 413"));
        assert_eq!(
            v.take_touches(),
            vec![crate::touch::Gesture::Pat, crate::touch::Gesture::Tap]
        );
        for _ in 0..TOUCH_KEEP + 3 {
            send(a, "POST", &format!("/touch?k={tok}"), tap);
        }
        assert_eq!(v.take_touches().len(), TOUCH_KEEP);
        assert!(send(a, "GET", &format!("/?k={tok}"), b"").contains("touch?k="));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn r159_script_read_endpoints_need_the_token_and_feed_the_run_loop() {
        let dir = std::env::temp_dir().join(format!("dc-webview-sr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = dir.join("stories");
        std::fs::create_dir_all(&st).unwrap();
        let body = "森の奥に、小さな灯りがありました。\n\nきつねがそっと近づきます。";
        std::fs::write(st.join("森の話.md"), body).unwrap();
        std::fs::write(dir.join("outside.md"), "外").unwrap();
        let mut sr = crate::script_read::ScriptRead::new(st.clone());
        let (v, tok) = WebView::start(
            "127.0.0.1:0",
            5,
            0.7,
            &dir.join("token"),
            Some(st.clone()),
            Some(sr.remote()),
            None,
        )
        .unwrap();
        let a = v.addr;
        let name = "%E6%A3%AE%E3%81%AE%E8%A9%B1.md";
        // 合言葉が無い・違う
        for k in ["", "&k=0000"] {
            for p in ["play", "stop", "pause", "resume"] {
                let r = ask(a, "POST", &format!("/stories/{p}?name={name}{k}"));
                assert!(r.starts_with("HTTP/1.1 403"), "{p} {k}: {r}");
            }
            assert!(ask(a, "GET", &format!("/stories/status?x=1{k}")).starts_with("HTTP/1.1 403"));
        }
        assert_eq!(
            sr.poll(0),
            Default::default(),
            "合言葉が無ければ何も積まない"
        );
        // 頁に「読む」の仕掛けがある
        assert!(ask(a, "GET", &format!("/stories?k={tok}")).contains("ctl(\"play\""));
        // GET では始めない
        assert!(ask(a, "GET", &format!("/stories/play?k={tok}&name={name}"))
            .starts_with("HTTP/1.1 405"));
        // 名前の誤り・置き場の外
        for bad in ["..%2Foutside.md", "%2Ftmp%2Fx.md", "a.doc", ".x.md"] {
            let r = ask(a, "POST", &format!("/stories/play?k={tok}&name={bad}"));
            assert!(r.starts_with("HTTP/1.1 400"), "{bad}: {r}");
        }
        assert!(
            ask(a, "POST", &format!("/stories/play?k={tok}&name=none.md"))
                .starts_with("HTTP/1.1 404")
        );
        assert_eq!(sr.poll(0), Default::default());
        // 読む
        let r = ask(a, "POST", &format!("/stories/play?k={tok}&name={name}"));
        assert!(
            r.starts_with("HTTP/1.1 200") && r.contains("\"starting\""),
            "{r}"
        );
        let p = sr.poll(0);
        assert!(p.started);
        let s = ask(a, "GET", &format!("/stories/status?k={tok}"));
        assert!(
            s.contains(r#"{"state":"playing","name":"森の話.md","index":1,"total":1"#),
            "{s}"
        );
        assert!(
            !s.contains("灯り") && !s.contains("きつね"),
            "様子に中身は無い"
        );
        assert!(sr.want(0, false).is_some());
        ask(a, "POST", &format!("/stories/pause?k={tok}"));
        assert!(sr.poll(1).cut);
        assert!(ask(a, "GET", &format!("/stories/status?k={tok}")).contains("\"paused\""));
        ask(a, "POST", &format!("/stories/resume?k={tok}"));
        sr.poll(2);
        assert!(ask(a, "GET", &format!("/stories/status?k={tok}")).contains("\"playing\""));
        ask(a, "POST", &format!("/stories/stop?k={tok}"));
        sr.poll(3);
        let s = ask(a, "GET", &format!("/stories/status?k={tok}"));
        assert!(
            s.contains("\"idle\"") && s.contains("\"last\":\"stop\""),
            "{s}"
        );
        assert!(!sr.active());

        // オフ（--script-read が無い）なら 404 で、始まらない
        let (v2, tok2) = WebView::start(
            "127.0.0.1:0",
            5,
            0.7,
            &dir.join("token"),
            Some(st.clone()),
            None,
            None,
        )
        .unwrap();
        let r = ask(
            v2.addr,
            "POST",
            &format!("/stories/play?k={tok2}&name={name}"),
        );
        assert!(r.starts_with("HTTP/1.1 404"), "{r}");
        assert!(
            ask(v2.addr, "GET", &format!("/stories/status?k={tok2}")).starts_with("HTTP/1.1 404")
        );

        // 合言葉が off なら、読み上げの頼みは断る（家の中の IP からでも）
        let mut sr3 = crate::script_read::ScriptRead::new(st.clone());
        let (v3, _) = WebView::start(
            "127.0.0.1:0",
            5,
            0.7,
            Path::new("off"),
            Some(st.clone()),
            Some(sr3.remote()),
            None,
        )
        .unwrap();
        let r = ask(v3.addr, "POST", &format!("/stories/play?name={name}"));
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(!sr3.poll(0).started);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn memory_page_needs_the_flag_and_the_token_and_asks_the_run_loop() {
        use crate::memory::page::{Ask, Remote, Reply, Target};
        let dir = std::env::temp_dir().join(format!("dc-webview-mem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (v0, tok0) =
            WebView::start("127.0.0.1:0", 5, 0.7, &dir.join("token"), None, None, None).unwrap();
        assert!(ask(v0.addr, "GET", &format!("/memory?k={tok0}")).starts_with("HTTP/1.1 404"));
        let r = Remote::new();
        let (v, tok) = WebView::start(
            "127.0.0.1:0",
            5,
            0.7,
            &dir.join("token"),
            None,
            None,
            Some(r.clone()),
        )
        .unwrap();
        let a = v.addr;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let loop_ = {
            let (r, stop, seen) = (r.clone(), stop.clone(), seen.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    for (id, q) in r.take() {
                        seen.lock().unwrap().push(q.clone());
                        r.answer(
                            id,
                            Reply {
                                status: "200 OK",
                                json: true,
                                body: "{\"turns\":[]}".into(),
                            },
                        );
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        assert!(ask(a, "GET", "/memory").starts_with("HTTP/1.1 403"));
        assert!(ask(a, "GET", "/memory/list?k=0000").starts_with("HTTP/1.1 403"));
        assert!(ask(a, "POST", "/memory/forget?kind=head").starts_with("HTTP/1.1 403"));
        assert!(seen.lock().unwrap().is_empty(), "合言葉が無ければ本体に頼まない");
        let p = ask(a, "GET", &format!("/memory?k={tok}"));
        assert!(p.starts_with("HTTP/1.1 200") && p.contains("memory/forget"), "{p}");
        let l = ask(a, "GET", &format!("/memory/list?k={tok}"));
        assert!(l.starts_with("HTTP/1.1 200") && l.contains("application/json") && l.ends_with("{\"turns\":[]}"), "{l}");
        assert!(ask(a, "GET", &format!("/memory/forget?k={tok}&kind=head")).starts_with("HTTP/1.1 405"));
        assert!(ask(a, "POST", &format!("/memory/list?k={tok}")).starts_with("HTTP/1.1 405"));
        assert!(ask(a, "POST", &format!("/memory/forget?k={tok}&kind=turn&date=x")).starts_with("HTTP/1.1 400"));
        let f = ask(a, "POST", &format!("/memory/forget?k={tok}&kind=week&id=2026-W47"));
        assert!(f.starts_with("HTTP/1.1 200"), "{f}");
        ask(a, "GET", &format!("/memory/diary?k={tok}&date=2026-11-27"));
        stop.store(true, Ordering::SeqCst);
        loop_.join().unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                Ask::List,
                Ask::Forget(Target::Week("2026-W47".into())),
                Ask::Diary("2026-11-27".into())
            ]
        );
        let (v3, _) = WebView::start(
            "127.0.0.1:0",
            5,
            0.7,
            Path::new("off"),
            None,
            None,
            Some(Remote::new()),
        )
        .unwrap();
        assert!(ask(v3.addr, "GET", "/memory/list").starts_with("HTTP/1.1 403"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_notes_are_decoded() {
        assert_eq!(pct_decode("%E5%A4%B1%E6%95%97%20x"), "失敗 x");
        assert_eq!(pct_decode("100%"), "100%");
        assert_eq!(pct_decode("%FF"), "%FF");
    }

    #[test]
    fn audio_streams_only_new_chunks_while_listening() {
        let dir = std::env::temp_dir().join(format!("dc-webaudio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (v, tok) =
            WebView::start("127.0.0.1:0", 5, 0.7, &dir.join("token"), None, None, None).unwrap();
        // 聞いている頁が無いときは捨てる
        v.push_audio(48_000, &[1, 2, 3]);
        let mut c = TcpStream::connect(v.addr).unwrap();
        write!(c, "GET /audio?k={tok} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let t = Instant::now();
        while v.audio_listeners() == 0 && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(v.audio_listeners(), 1);
        v.push_audio(48_000, &[7, -8]);
        let want = audio_frame(48_000, &[7, -8]);
        let mut got = Vec::new();
        let mut b = [0u8; 256];
        while !got.ends_with(&want) && t.elapsed() < Duration::from_secs(3) {
            let n = std::io::Read::read(&mut c, &mut b).unwrap();
            got.extend_from_slice(&b[..n]);
        }
        let text = String::from_utf8_lossy(&got);
        assert!(text.starts_with("HTTP/1.1 200"), "{text}");
        assert!(got.ends_with(&want));
        // 前の声（つなぐ前の 1, 2, 3）は流さない
        assert!(!got.windows(6).any(|w| w == [1u8, 0, 2, 0, 3, 0]));
        assert_eq!(&want[..8], &[0x80, 0xbb, 0, 0, 2, 0, 0, 0]);
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `/audio` の本体（HTTP 頭のあと）を区切りに分ける。途中までしか無い最後の断片は捨てる
    fn audio_frames(got: &[u8]) -> Vec<(u32, Vec<i16>)> {
        let sep = b"\r\n\r\n";
        let start = got
            .windows(sep.len())
            .position(|w| w == sep)
            .map(|i| i + sep.len())
            .unwrap_or(0);
        let body = &got[start..];
        let mut i = 0;
        let mut out = Vec::new();
        while i + 8 <= body.len() {
            let rate = u32::from_le_bytes(body[i..i + 4].try_into().unwrap());
            let n = u32::from_le_bytes(body[i + 4..i + 8].try_into().unwrap()) as usize;
            let end = i + 8 + n * 2;
            if end > body.len() {
                break;
            }
            let pcm = body[i + 8..end]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect();
            out.push((rate, pcm));
            i = end;
        }
        out
    }

    #[test]
    fn cut_audio_drops_queued_chunks_and_signals_cut() {
        let dir = std::env::temp_dir().join(format!("dc-webaudio-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (v, tok) =
            WebView::start("127.0.0.1:0", 5, 0.7, &dir.join("token"), None, None, None).unwrap();
        let mut c = TcpStream::connect(v.addr).unwrap();
        write!(c, "GET /audio?k={tok} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let t = Instant::now();
        while v.audio_listeners() == 0 && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(v.audio_listeners(), 1);
        // 今の段の標本を積む
        v.push_audio(48_000, &[11, 12, 13]);
        let first = audio_frame(48_000, &[11, 12, 13]);
        let mut got = Vec::new();
        let mut b = [0u8; 256];
        while !got.windows(first.len()).any(|w| w == first.as_slice())
            && t.elapsed() < Duration::from_secs(3)
        {
            let n = std::io::Read::read(&mut c, &mut b).unwrap();
            got.extend_from_slice(&b[..n]);
        }
        assert!(
            got.windows(first.len()).any(|w| w == first.as_slice()),
            "最初の段が届いていない"
        );
        // 途中で替えたときに、溜まっていた先とこれから作る声を切る
        v.cut_audio();
        v.push_audio(48_000, &[21, 22]);
        let cut = audio_frame(AUDIO_CUT_RATE, &[]);
        let next = audio_frame(48_000, &[21, 22]);
        while !(got.windows(cut.len()).any(|w| w == cut.as_slice())
            && got.windows(next.len()).any(|w| w == next.as_slice()))
            && t.elapsed() < Duration::from_secs(3)
        {
            let n = std::io::Read::read(&mut c, &mut b).unwrap();
            got.extend_from_slice(&b[..n]);
        }
        let frames: Vec<_> = audio_frames(&got)
            .into_iter()
            .filter(|(rate, pcm)| !(*rate == 0 && pcm.is_empty()))
            .collect();
        let cut_at = frames
            .iter()
            .position(|(rate, pcm)| *rate == AUDIO_CUT_RATE && pcm.is_empty())
            .expect("途切れ印が無い");
        let after: Vec<_> = frames[cut_at + 1..]
            .iter()
            .filter(|(rate, _)| *rate != AUDIO_CUT_RATE)
            .cloned()
            .collect();
        assert!(
            after
                .iter()
                .any(|(rate, pcm)| *rate == 48_000 && pcm == &[21, 22]),
            "途切れ印のあとに新しい段が無い: {after:?}"
        );
        assert!(
            after
                .iter()
                .all(|(rate, pcm)| !(*rate == 48_000 && pcm == &[11, 12, 13])),
            "途切れ印のあとに古い段が残っている: {after:?}"
        );
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_and_action_endpoints_work_with_token() {
        let (v, tok) = WebView::start(
            "127.0.0.1:0",
            5,
            0.7,
            Path::new("off"),
            None,
            None,
            None,
        )
        .unwrap();
        let _ = tok;
        v.set_status(r#"{"luna":"お休み中","cat":"お出かけ中"}"#.to_string());
        let st = ask(v.addr, "GET", "/status");
        assert!(st.contains("200 OK") && st.contains("お出かけ中"), "{st}");
        let bad = ask(v.addr, "GET", "/action?do=play");
        assert!(bad.contains("405"), "{bad}");
        let ok = ask(v.addr, "POST", "/action?do=play");
        assert!(ok.contains("204"), "{ok}");
        let ok2 = ask(v.addr, "POST", "/action?do=pomo");
        assert!(ok2.contains("204"), "{ok2}");
        let ok3 = ask(v.addr, "POST", "/action?do=talk");
        assert!(ok3.contains("204"), "{ok3}");
        let ok4 = ask(v.addr, "POST", "/action?do=mute");
        assert!(ok4.contains("204"), "{ok4}");
        assert_eq!(
            v.take_actions(),
            vec![
                WebAction::Play,
                WebAction::TogglePomo,
                WebAction::Talk,
                WebAction::ToggleMute,
            ]
        );
        assert!(ask(v.addr, "POST", "/action?do=look").contains("204"));
        assert!(ask(v.addr, "POST", "/action?do=watch").contains("204"));
        assert_eq!(
            v.take_actions(),
            vec![WebAction::Look, WebAction::ToggleWatch]
        );
    }

    #[test]
    fn say_endpoint_validates_and_enqueues_text() {
        let (v, _) = WebView::start(
            "127.0.0.1:0",
            5,
            0.7,
            Path::new("off"),
            None,
            None,
            None,
        )
        .unwrap();
        assert!(ask(v.addr, "GET", "/say").contains("405"));
        let post_body = |body: &str| {
            let mut c = TcpStream::connect(v.addr).unwrap();
            let req = format!(
                "POST /say HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            c.write_all(req.as_bytes()).unwrap();
            let mut res = String::new();
            let _ = std::io::Read::read_to_string(&mut c, &mut res);
            res
        };
        assert!(post_body("   ").contains("400"));
        assert!(post_body("おはよう\n今日は寒いね").contains("204"));
        assert_eq!(
            v.take_actions(),
            vec![WebAction::Say("おはよう 今日は寒いね".to_string())]
        );
    }

    #[test]
    fn json_escape_handles_quotes_newlines_and_control_chars() {
        assert_eq!(
            json_escape("ルナ「\"おかえり\"\\n」\n\t\x01"),
            "ルナ「\\\"おかえり\\\"\\\\n」\\n\\t\\u0001"
        );
    }
}
