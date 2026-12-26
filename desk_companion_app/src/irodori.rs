//! r10・r11: Irodori-TTS（Aratako、MIT）を別の処理として常駐させる声の作り手。
//! 起動用のスクリプト（`voice_irodori/irodori_voice_server.py` を動かすもの）を子として立て、
//! 標準入力へ 1 行の JSON で文を渡し、標準出力から `IRDA` + 周波数 + 標本数 + i16 の標本を受け取る。
//! 声はパイプとメモリの中だけ（ファイルに書かない）。caption で声の様子を指定する。
//! r15（オーナー 2026-11-03 20:49「自己参照を標準にしてください」）: 既定で自己参照を使う。子に環境変数
//! `IRODORI_SELF_REF=1` と `IRODORI_CAPTION`（頼みと同じ caption）を渡し、子が立ち上げのときに caption だけ・seed 0 で
//! 決まった 2 文を作って、その声をメモリの中で参照にする（第三者の声は使わない。参照も声もファイルに書かない）。
//! r16（オーナー 2026-11-03 21:55「自己参照よりはサンプルに寄せる方向性で、実際に使う時にも使えるように進めてほしい」）:
//! 既定はサンプルの声を参照にする（`RefMode::Sample`）。子に `IRODORI_REF_MODE`（sample・self・none）、`IRODORI_REF_FILES`
//! （`--ref` で渡したファイル。改行で区切る）、`IRODORI_REF_DIR`（`--ref-dir`。無ければ起動用スクリプトの既定）を渡す。
//! サンプルが無い・短すぎる・壊れているときは子の側で自己参照に戻る（落とさない。`voice_irodori/ref_audio.py`）。
//!
//! r11 の見張り: 子が終わった・返事の並びが崩れた・時間切れのときは、子を止めて立て直し、その文をもう 1 度だけ頼む。
//! 2 度目も失敗した文は「作れなかった」（声なしで終わり）として返し、`take_error` で理由を渡す。
//! 立て直しが `max_restarts` 回を超えたら、それ以降は頼みを受けない（`begin` が誤りを返す）。
//! 終わるとき（Drop）は標準入力を閉じて少し待ち、残っていれば止める（子を残さない）。

use std::collections::VecDeque;
use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use crate::voice::{VoiceChunk, VoiceSource};

/// r16: 参照の声の形
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefMode {
    /// サンプルの声（既定。読めなければ子の側で自己参照に戻る）
    Sample,
    /// 自己参照（caption だけ・seed 0 で作った自分の声）
    SelfRef,
    /// 参照なし（caption だけ）
    None,
}

impl RefMode {
    pub fn env(self) -> &'static str {
        match self {
            RefMode::Sample => "sample",
            RefMode::SelfRef => "self",
            RefMode::None => "none",
        }
    }
}

#[derive(Debug, Clone)]
pub struct IrodoriOptions {
    /// 1 つの頼みの返事を待つ長さ（その文を渡してから。前の文の返事が来てから数える）
    pub request_timeout: Duration,
    /// 子の起動から準備（IRDR）までを待つ長さ
    pub ready_timeout: Duration,
    /// 立て直しの回数の上限（これを超えたら頼みを受けない）
    pub max_restarts: u32,
    /// 終わるとき、標準入力を閉じてから子が自分で終わるのを待つ長さ
    pub exit_grace: Duration,
    /// r16: 参照の声の形（既定はサンプル）
    pub ref_mode: RefMode,
    /// r16: サンプルのファイル（「パス」か「パス@始め,終わり」。空なら置き場 `ref_dir` か起動用スクリプトの既定の置き場）
    pub ref_files: Vec<String>,
    /// r16: サンプルの置き場（refs.txt があればその並び、無ければ音のファイルを名前の順）
    pub ref_dir: Option<String>,
    /// r18: 返事の最初の区切りは長さの予測を飛ばし、字から見積もった長さで作る（短い区切りだけ。子の側で判断）
    pub fast_first: bool,
    /// r18: 話し始めを見つけたら、手が空いていれば鳴らさない短い声を 1 つ作って温める（声は捨てる）
    pub warm_ping: bool,
    /// r22b: 区切りの最小の字数（これより短い区切りは次とつなげる）。r23 から既定 8（r22 までは 4。`--split-min 4` で戻す）。短い区切りは声が崩れやすい（`docs/records/history.md` §27）
    pub split_min_chars: usize,
    /// 読点「、」でも区切るか（既定 true。`--no-split-comma` で false にすると、読点終わりの切れ端から出る末尾ゴミを抑えられる）
    pub split_comma: bool,
    /// 末尾の「言葉にならない言葉」対策のモード（`wave`・`asr`・`asr-always`・`off`）。None ならオフ（`--tail-clean MODE`）
    pub tail_clean: Option<String>,
    /// 末尾クリーンアップ後も急断・語尾欠けが残るとき、別 seed で 1 度だけ作り直して良い方を選ぶ（`--tail-retry`、既定 false）
    pub tail_retry: bool,
    /// r25: 短い文（12 モーラ以下）の長さの上限・見積もりに足す余白（ms）。既定 0。`--short-pad ms`
    pub short_pad_ms: u32,
    /// r25: 長さの予測に掛ける倍率（既定 1.0）。`--duration-scale X`
    pub duration_scale: f32,
    /// r25: 誤りの記録と子（仲立ち）の記録に作る文を書くか。既定 false（字数だけ）。`--log-text` で true
    pub log_text: bool,
    /// r24: 最初の区切りだけの最小の字数（None なら `split_min_chars`）。`--first-split-min N`
    pub first_split_min: Option<usize>,
    /// r24: 最初の区切りの num_steps（None ならモデルの既定 4）。`--first-steps N`
    pub first_steps: Option<u32>,
    /// r26: 短い区切り（12 字以下）を K 個の seed で作り、参照との話者の近さが高いものを使う（1 なら使わない）。`--melt-pick K`
    pub melt_pick: u32,
    /// r26: 短い区切りの近さが 0.324 以下（溶け）なら、別の seed で 1 度だけ作り直す。r27 で既定オン（`--no-melt-retry` でオフ）
    pub melt_retry: bool,
    /// r26: 短い区切り（12 字以下）の終わりの「。」を、声に渡す文だけ「！」にする。`--melt-punct`
    pub melt_punct: bool,
    /// r26: Irodori のモデル（Hugging Face の名前か置き場のパス）。None なら仲立ちの既定（Aratako/Irodori-TTS-v4.1-Small-MF）。`--irodori-model M`
    pub model: Option<String>,
    /// 夜間 B: 声に渡す文だけ終わりの「。」「、」を「！」にする（文末の切れを減らす試し）。既定 false。`--end-bang`
    pub end_bang: bool,
    /// r33: 区切りの最後 10ms が -30 dBFS を超えた（切れた）ときだけ、終わりの「。」「、」を「！」にして作り直す。既定 false。`--end-bang-on-cut`
    pub end_bang_on_cut: bool,
    /// r101: おやすみモード（声の様子を替えている間）の文を K 個の seed で作り、Haas で聞き取り直して文にいちばん近い声を使う
    /// （1 なら使わない。`--story-pick K`）。仲立ちが Haas を読めないときは選ばずに 1 つだけ作る
    pub asr_pick: u32,
    /// r101: 選ぶのに使う Haas（libspeech, GGUF）。`--haas` と同じもの。あれば子に渡す（`--story-pick`・`--story-prepare` のときだけ入れる）
    pub asr_paths: Option<(String, String)>,
    /// r105: 前もって作った声をファイルにも取っておく置き場（立ち直しても作り直さない）。子に `IRODORI_PREPARED_DIR` で渡す。
    /// None ならメモリの中だけ（r101 のまま）。`--story-prepare-dir DIR`
    pub prepared_dir: Option<String>,
}

/// r26: 溶けの手当ての子への渡し方。どちらかを使うときは話者の近さの見分け（IRODORI_SPK_CHECK=1）も入れる
pub fn melt_env(o: &IrodoriOptions) -> Vec<(&'static str, String)> {
    let on = o.melt_pick > 1 || o.melt_retry;
    let mut v = vec![
        ("IRODORI_MELT_PICK", o.melt_pick.max(1).to_string()),
        (
            "IRODORI_MELT_RETRY",
            if o.melt_retry { "1" } else { "0" }.to_string(),
        ),
        (
            "IRODORI_MELT_PUNCT",
            if o.melt_punct { "1" } else { "0" }.to_string(),
        ),
    ];
    if on {
        v.push(("IRODORI_SPK_CHECK", "1".to_string()));
    }
    v
}

impl Default for IrodoriOptions {
    fn default() -> Self {
        Self {
            request_timeout: Duration::from_secs(60),
            ready_timeout: Duration::from_secs(300),
            max_restarts: 5,
            exit_grace: Duration::from_secs(3),
            ref_mode: RefMode::Sample,
            ref_files: Vec::new(),
            ref_dir: None,
            fast_first: true,
            warm_ping: true,
            split_min_chars: 8,
            split_comma: true,
            tail_clean: None,
            tail_retry: false,
            short_pad_ms: 0,
            duration_scale: 1.0,
            log_text: false,
            first_split_min: None,
            first_steps: None,
            melt_pick: 1,
            melt_retry: true, // r27: 既定の変更（オフ→オン）
            melt_punct: false,
            model: None,
            end_bang: false,
            end_bang_on_cut: false,
            asr_pick: 1,
            asr_paths: None,
            prepared_dir: None,
        }
    }
}

pub(crate) enum IrodoriMsg {
    Ready,
    Audio { rate: u32, samples: Vec<i16> },
    Closed(String),
}

/// 声の作り手が英字のまま読み違える名前（大文字・小文字は問わない。長いものから）。
/// 「Claude」を「クラウデ」と読むので、声にする文だけ読み替える（画面の字幕・記録は元の書き方のまま）
pub const READINGS: &[(&str, &str)] = &[
    ("claude code", "クロードコード"),
    ("claude", "クロード"),
    ("gemini", "ジェミニ"),
];

/// 声にする文の読み替え。英字の語の途中（例 `claudette`）では替えない
pub fn spoken(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let (b, lb) = (text.as_bytes(), lower.as_bytes());
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'outer: while i < b.len() {
        let before_ok = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        if before_ok {
            for (w, r) in READINGS {
                let wb = w.as_bytes();
                if lb[i..].starts_with(wb)
                    && b.get(i + wb.len()).is_none_or(|c| !c.is_ascii_alphanumeric())
                {
                    out.push_str(r);
                    i += wb.len();
                    continue 'outer;
                }
            }
        }
        // 文字の切れ目まで写す（ASCII の小文字化はバイトの位置を変えない）
        let ch = text[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}
pub(crate) fn read_irodori<R: std::io::Read>(mut r: R, tx: Sender<IrodoriMsg>) {
    let mut tag = [0u8; 4];
    loop {
        if let Err(e) = r.read_exact(&mut tag) {
            let _ = tx.send(IrodoriMsg::Closed(format!("読めない: {e}")));
            return;
        }
        match &tag {
            b"IRDR" => {
                let _ = tx.send(IrodoriMsg::Ready);
            }
            b"IRDA" => {
                let mut h = [0u8; 8];
                if r.read_exact(&mut h).is_err() {
                    let _ = tx.send(IrodoriMsg::Closed("途中で切れた".into()));
                    return;
                }
                let rate = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
                let n = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
                let mut b = vec![0u8; n * 2];
                if r.read_exact(&mut b).is_err() {
                    let _ = tx.send(IrodoriMsg::Closed("途中で切れた".into()));
                    return;
                }
                let samples: Vec<i16> = b
                    .chunks_exact(2)
                    .map(|c| i16::from_le_bytes([c[0], c[1]]))
                    .collect();
                b.iter_mut().for_each(|x| *x = 0);
                let _ = tx.send(IrodoriMsg::Audio { rate, samples });
            }
            _ => {
                let _ = tx.send(IrodoriMsg::Closed(format!("知らない印 {tag:?}")));
                return;
            }
        }
    }
}

struct Proc {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<IrodoriMsg>,
    started: Instant,
    ready: bool,
}

impl Proc {
    fn spawn(launcher: &str, caption: &str, o: &IrodoriOptions) -> Result<Self, String> {
        let mut cmd = Command::new(launcher);
        // IRODORI_SELF_REF は r15 の仲立ちとの互換のため（参照なしのときだけ 0）
        cmd.env("IRODORI_CAPTION", caption)
            .env("IRODORI_REF_MODE", o.ref_mode.env())
            .env(
                "IRODORI_SELF_REF",
                if o.ref_mode == RefMode::None {
                    "0"
                } else {
                    "1"
                },
            )
            .env("IRODORI_REF_FILES", o.ref_files.join("\n"))
            .env("IRODORI_SHORT_PAD_MS", o.short_pad_ms.to_string())
            .env("IRODORI_DURATION_SCALE", o.duration_scale.to_string())
            .env("IRODORI_LOG_TEXT", if o.log_text { "1" } else { "0" })
            .env("IRODORI_END_BANG", if o.end_bang { "1" } else { "0" })
            .env(
                "IRODORI_END_BANG_ON_CUT",
                if o.end_bang_on_cut { "1" } else { "0" },
            );
        if let Some(m) = &o.tail_clean {
            cmd.env("IRODORI_TAIL_CLEAN", m);
        }
        if o.tail_retry {
            cmd.env("IRODORI_TAIL_RETRY", "1");
        }
        if let Some(m) = &o.model {
            cmd.env("IRODORI_CHECKPOINT", m);
        }
        for (k, v) in melt_env(o) {
            cmd.env(k, v);
        }
        if let Some(d) = &o.ref_dir {
            cmd.env("IRODORI_REF_DIR", d);
        }
        if let Some(d) = &o.prepared_dir {
            cmd.env("IRODORI_PREPARED_DIR", d);
        }
        if let Some((lib, model)) = &o.asr_paths {
            cmd.env("IRODORI_ASR_LIB", lib)
                .env("IRODORI_ASR_MODEL", model);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = spawn_retry(&mut cmd)
            .map_err(|e| format!("Irodori の起動用スクリプトを立てられない {launcher}: {e}"))?;
        let stdout = child.stdout.take().ok_or("標準出力が無い")?;
        let stdin = child.stdin.take();
        let (tx, rx) = channel();
        std::thread::spawn(move || read_irodori(std::io::BufReader::new(stdout), tx));
        Ok(Self {
            child,
            stdin,
            rx,
            started: Instant::now(),
            ready: false,
        })
    }

    fn send(&mut self, line: &str) -> Result<(), String> {
        let w = self.stdin.as_mut().ok_or("標準入力が閉じている")?;
        w.write_all(line.as_bytes())
            .and_then(|_| w.flush())
            .map_err(|e| format!("渡せない: {e}"))
    }

    /// 止める（標準入力を閉じ、`grace` だけ自分で終わるのを待ち、残っていれば止めて片付ける）。
    fn stop(mut self, grace: Duration) {
        self.stdin = None;
        let t = Instant::now();
        while t.elapsed() < grace {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }
}

fn pid_is_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub struct IrodoriVoice {
    launcher: String,
    pub caption: String,
    pub seed: i64,
    pub opts: IrodoriOptions,
    proc: Option<Proc>,
    /// 頼んで返事を待っている文（前から順に返事が来る）と、頼んだ回数
    queue: VecDeque<Pending>,
    /// r18: 次の頼みが返事の最初の区切りか
    first: bool,
    /// r18: 温めた回数と、頼んだときにまだ温めの声を作っていた回数（その分だけ待つ。記録用）
    pub warmed: u64,
    pub behind_warm: u64,
    /// 先頭の頼みの待ちの始まり
    head_since: Option<Instant>,
    /// 最初の起動から最初の準備までの時間（ms）
    pub ready_ms: Option<u128>,
    pub restarts: u32,
    pub ok: u64,
    pub failed: u64,
    dead: bool,
    last_error: Option<String>,
    /// 立て直しの記録（理由）
    pub events: Vec<String>,
    /// r97: 一時的な声の様子（お話のとき）。None なら `caption`
    style: Option<String>,
    /// r105: 最後に立て直した時。`RESTART_RESET` より前なら、立て直しの数を数え直す（長く動かすと 5 回はすぐ届く）
    last_restart: Option<Instant>,
    /// r105: 立て直しの数を超えて止めた時。`REVIVE_AFTER` たったら、もう一度立ててみる
    dead_at: Option<Instant>,
    /// r105: 前もって作る声を休む期限（1 つに `PREPARE_SLOW` より長くかかった・時間切れになったとき）
    prepare_pause_until: Option<Instant>,
    pub prepare_pauses: u64,
    pub revived: u64,
    /// r166: 夜間の作業のため意図的に止めている（`dead` とは別）
    parked: bool,
    /// park したときの子の pid（落ちたかを待つ）
    parked_pid: Option<u32>,
}

/// r105: 立て直しの数を数え直すまでの時間
pub const RESTART_RESET: Duration = Duration::from_secs(30 * 60);
/// r105: 止めてから、もう一度立ててみるまでの時間
pub const REVIVE_AFTER: Duration = Duration::from_secs(10 * 60);
/// r105: 前もって作る声 1 つにこれより長くかかったら、Mac が苦しい（メモリ・GPU）とみて休む
pub const PREPARE_SLOW: Duration = Duration::from_secs(20);
pub const PREPARE_PAUSE: Duration = Duration::from_secs(30 * 60);

impl IrodoriVoice {
    /// 起動用のスクリプトを立てる（読み込みは子の側で進む。準備を待つときは `wait_ready`）。
    pub fn spawn(launcher: &str, caption: &str) -> Result<Self, String> {
        Self::spawn_with(launcher, caption, IrodoriOptions::default())
    }

    pub fn spawn_with(launcher: &str, caption: &str, opts: IrodoriOptions) -> Result<Self, String> {
        let p = Proc::spawn(launcher, caption, &opts)?;
        Ok(Self {
            launcher: launcher.to_string(),
            caption: caption.to_string(),
            seed: 0,
            opts,
            proc: Some(p),
            queue: VecDeque::new(),
            first: false,
            warmed: 0,
            behind_warm: 0,
            head_since: None,
            style: None,
            ready_ms: None,
            restarts: 0,
            ok: 0,
            failed: 0,
            dead: false,
            last_error: None,
            events: Vec::new(),
            last_restart: None,
            dead_at: None,
            prepare_pause_until: None,
            prepare_pauses: 0,
            revived: 0,
            parked: false,
            parked_pid: None,
        })
    }

    /// 今の子の処理の番号（確かめ用）。
    pub fn pid(&self) -> Option<u32> {
        self.proc.as_ref().map(|p| p.pid())
    }

    pub fn is_ready(&self) -> bool {
        self.proc.as_ref().map(|p| p.ready).unwrap_or(false)
    }

    /// 準備ができるまで待つ（最大 `limit`）。
    pub fn wait_ready(&mut self, limit: Duration) -> Result<u128, String> {
        let t = Instant::now();
        loop {
            if self.is_ready() {
                return Ok(self.ready_ms.unwrap_or_else(|| {
                    self.proc
                        .as_ref()
                        .map(|p| p.started.elapsed().as_millis())
                        .unwrap_or(0)
                }));
            }
            if self.dead {
                return Err(self.last_error.clone().unwrap_or_else(|| "止まった".into()));
            }
            if t.elapsed() > limit {
                return Err(format!("準備を待てない（{} 秒）", limit.as_secs()));
            }
            self.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn line_for(&self, p: &Pending) -> String {
        if let Some((cap, seed)) = &p.pre {
            return format!(
                "{{\"text\":\"{}\",\"caption\":\"{}\",\"seed\":{seed},\"prerender\":true}}\n",
                json_escape(&spoken(&p.text)),
                json_escape(cap)
            );
        }
        let steps;
        let extra = match (p.ping, p.fast, self.opts.first_steps) {
            (true, _, _) => ",\"est_duration\":true,\"num_steps\":1",
            (false, true, Some(n)) => {
                steps = format!(",\"est_duration\":true,\"num_steps\":{n}");
                steps.as_str()
            }
            (false, true, None) => ",\"est_duration\":true",
            _ => "",
        };
        // r101: おやすみモードの声（様子を替えている間）は、いくつか作って聞き取りで選ぶ
        let pick = if self.style.is_some() && self.opts.asr_pick > 1 && !p.ping {
            format!(",\"asr_pick\":{}", self.opts.asr_pick)
        } else {
            String::new()
        };
        format!(
            "{{\"text\":\"{}\",\"caption\":\"{}\",\"seed\":{}{extra}{pick}}}\n",
            json_escape(&spoken(&p.text)),
            json_escape(self.style.as_deref().unwrap_or(&self.caption)),
            self.seed
        )
    }

    /// 子からの知らせを読み、時間切れ・終わりを見張る。届いた声（または失敗）を 1 つ返す。
    fn pump(&mut self) -> Option<VoiceChunk> {
        let p = self.proc.as_mut()?;
        {
            match p.rx.try_recv() {
                Ok(IrodoriMsg::Ready) => {
                    p.ready = true;
                    if self.ready_ms.is_none() {
                        self.ready_ms = Some(p.started.elapsed().as_millis());
                    }
                    // 立て直しの後: 待っていた文をまとめて渡し直す
                    self.queue.retain(|q| !q.ping && q.pre.is_none());
                    let lines: Vec<String> = self.queue.iter().map(|q| self.line_for(q)).collect();
                    let p = self.proc.as_mut().expect("proc");
                    for l in lines {
                        if let Err(e) = p.send(&l) {
                            return self.fail(format!("渡し直せない: {e}"));
                        }
                    }
                    self.head_since = Some(Instant::now());
                    return None;
                }
                Ok(IrodoriMsg::Audio { rate, mut samples }) => {
                    let Some(Pending {
                        text, ping, pre, ..
                    }) = self.queue.pop_front()
                    else {
                        return self.fail("頼んでいない声が来た".into());
                    };
                    let took = self.head_since.map(|t| t.elapsed());
                    self.head_since = Some(Instant::now());
                    if pre.is_some() && took.is_some_and(|t| t > PREPARE_SLOW) {
                        self.pause_prepare();
                    }
                    if ping || pre.is_some() {
                        // 温めるための声は鳴らさずに捨てる（メモリの中だけ）
                        samples.iter_mut().for_each(|x| *x = 0);
                        return None;
                    }
                    if rate == 0 {
                        self.failed += 1;
                        self.last_error = Some(format!(
                            "子の側で作れなかった: {}",
                            crate::run::said(&text, self.opts.log_text)
                        ));
                        return Some(VoiceChunk {
                            done: true,
                            ..VoiceChunk::default()
                        });
                    }
                    self.ok += 1;
                    return Some(VoiceChunk {
                        samples,
                        rate,
                        done: true,
                    });
                }
                Ok(IrodoriMsg::Closed(e)) => {
                    let code = self
                        .proc
                        .as_mut()
                        .and_then(|p| p.child.try_wait().ok().flatten())
                        .map(|s| format!("、終わりの値 {s}"))
                        .unwrap_or_default();
                    return self.fail(format!("子の処理が終わった・返事が崩れた（{e}{code}）"));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    return self.fail("子からの読み手が止まった".into())
                }
            }
        }
        let p = self.proc.as_ref()?;
        if !p.ready && p.started.elapsed() > self.opts.ready_timeout {
            return self.fail(format!(
                "準備の時間切れ（{} 秒）",
                self.opts.ready_timeout.as_secs()
            ));
        }
        if p.ready
            && !self.queue.is_empty()
            && self
                .head_since
                .map(|t| t.elapsed() > self.opts.request_timeout)
                .unwrap_or(false)
        {
            return self.fail(format!(
                "返事の時間切れ（{} 秒）",
                self.opts.request_timeout.as_secs_f32()
            ));
        }
        None
    }

    /// 子を止めて立て直す。先頭の文は 2 度目の失敗なら「作れなかった」で返す。
    fn fail(&mut self, reason: String) -> Option<VoiceChunk> {
        if let Some(p) = self.proc.take() {
            p.stop(Duration::from_millis(200));
        }
        self.events.push(reason.clone());
        self.last_error = Some(reason.clone());
        // r105: 前もって作る声の頼みで止まったら、しばらく作らない
        if self.queue.front().is_some_and(|q| q.pre.is_some()) {
            self.pause_prepare();
        }
        if self
            .last_restart
            .is_some_and(|t| t.elapsed() > RESTART_RESET)
        {
            self.restarts = 0;
        }
        let mut out = None;
        while self.queue.front().is_some_and(|q| q.ping) {
            self.queue.pop_front();
        }
        // r101: 前もって作る声は作り直さない
        self.queue.retain(|q| q.pre.is_none());
        if let Some(Pending { text, tries, .. }) = self.queue.front_mut() {
            *tries += 1;
            if *tries >= 2 {
                let t = text.clone();
                self.queue.pop_front();
                self.failed += 1;
                self.last_error = Some(format!(
                    "{reason}。{}は作れなかった",
                    crate::run::said(&t, self.opts.log_text)
                ));
                out = Some(VoiceChunk {
                    done: true,
                    ..VoiceChunk::default()
                });
            }
        }
        if self.restarts >= self.opts.max_restarts {
            self.dead = true;
            self.dead_at = Some(Instant::now());
            self.last_error = Some(format!(
                "{reason}。立て直しが {} 回を超えたので止めた",
                self.opts.max_restarts
            ));
            let n = self.queue.len();
            self.queue.clear();
            self.failed += n as u64;
            if out.is_none() && n > 0 {
                out = Some(VoiceChunk {
                    done: true,
                    ..VoiceChunk::default()
                });
            }
            return out;
        }
        self.restarts += 1;
        self.last_restart = Some(Instant::now());
        match Proc::spawn(&self.launcher, &self.caption, &self.opts) {
            Ok(p) => self.proc = Some(p),
            Err(e) => {
                self.dead = true;
                self.last_error = Some(format!("{reason}。立て直せない: {e}"));
                self.queue.clear();
                if out.is_none() {
                    out = Some(VoiceChunk {
                        done: true,
                        ..VoiceChunk::default()
                    });
                }
            }
        }
        self.head_since = None;
        out
    }
}

impl IrodoriVoice {
    fn pause_prepare(&mut self) {
        self.prepare_pause_until = Some(Instant::now() + PREPARE_PAUSE);
        self.prepare_pauses += 1;
    }

    /// r166: 子を止める。立て直し回数や `dead` は変えない。
    pub fn park(&mut self) -> Result<(), String> {
        if self.parked {
            return Ok(());
        }
        self.queue.clear();
        self.head_since = None;
        if let Some(p) = self.proc.take() {
            self.parked_pid = Some(p.pid());
            p.stop(self.opts.exit_grace);
        } else {
            self.parked_pid = None;
        }
        self.parked = true;
        self.events
            .push("夜間の作業のため声の子を止めた".into());
        Ok(())
    }

    /// r166: 止めていた子を立て直す。失敗しても `parked` のまま（また試す）。
    pub fn resume(&mut self) -> Result<(), String> {
        if !self.parked && self.proc.is_some() {
            return Ok(());
        }
        if self.proc.is_some() {
            self.parked = false;
            self.parked_pid = None;
            return Ok(());
        }
        match Proc::spawn(&self.launcher, &self.caption, &self.opts) {
            Ok(p) => {
                self.proc = Some(p);
                self.parked = false;
                self.parked_pid = None;
                self.head_since = None;
                self.events
                    .push("夜間の作業が終わったので声の子を戻した".into());
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    pub fn is_parked(&self) -> bool {
        self.parked
    }

    pub fn park_settled(&self) -> bool {
        match self.parked_pid {
            None => true,
            Some(pid) => !pid_is_alive(pid),
        }
    }

    /// r105: 立て直しの数を超えて止めてから `REVIVE_AFTER` たっていれば、もう一度立てる（準備は子の側で進む）。立てたら true
    fn maybe_revive(&mut self) -> bool {
        if self.parked {
            return false;
        }
        if !self.dead || self.dead_at.is_none_or(|t| t.elapsed() <= REVIVE_AFTER) {
            return false;
        }
        self.dead_at = Some(Instant::now());
        match Proc::spawn(&self.launcher, &self.caption, &self.opts) {
            Ok(p) => {
                self.proc = Some(p);
                self.dead = false;
                self.restarts = 0;
                self.last_restart = Some(Instant::now());
                self.revived += 1;
                self.head_since = None;
                self.events
                    .push("止めてから時間がたったので、もう一度立てた".into());
                true
            }
            Err(e) => {
                self.last_error = Some(format!("もう一度立てられない: {e}"));
                false
            }
        }
    }
}

impl Drop for IrodoriVoice {
    fn drop(&mut self) {
        if let Some(p) = self.proc.take() {
            p.stop(self.opts.exit_grace);
        }
    }
}

impl VoiceSource for IrodoriVoice {
    fn set_style(&mut self, caption: Option<&str>) {
        self.style = caption.map(str::to_string);
    }
    fn name(&self) -> String {
        let r = match self.opts.ref_mode {
            RefMode::Sample if self.opts.ref_files.is_empty() => {
                format!(
                    "参照: サンプルの声（置き場 {}。読めなければ自己参照に戻る。メモリの中）",
                    self.opts
                        .ref_dir
                        .as_deref()
                        .unwrap_or("起動用スクリプトの既定")
                )
            }
            RefMode::Sample => format!(
                "参照: サンプルの声（{} ファイル。読めなければ自己参照に戻る。メモリの中）",
                self.opts.ref_files.len()
            ),
            RefMode::SelfRef => {
                "参照: 自己参照（caption だけ・seed 0 で作った自分の声、メモリの中）".to_string()
            }
            RefMode::None => "参照の声なし".to_string(),
        };
        let f = |b: bool| if b { "する" } else { "しない" };
        format!("Irodori-TTS（別の処理 {}、{r}、caption「{}」、最初の区切りを速く作る: {}、話し始めに温める: {}）", self.launcher, self.caption, f(self.opts.fast_first), f(self.opts.warm_ping))
    }

    fn begin(&mut self, text: &str) -> Result<(), String> {
        if self.parked {
            return Err("夜間の作業中で声の子を止めている".into());
        }
        // r105: 止めていたら、時間がたっていれば立て直す（この頼みは代わりの声のまま。準備ができたら次から使う）
        if self.maybe_revive() {
            return Err(
                "止めていた声の作り手をもう一度立てた（準備ができるまで代わりの声）".into(),
            );
        }
        if self.dead {
            return Err(self.last_error.clone().unwrap_or_else(|| "止まった".into()));
        }
        // 温めの声が届いていれば先に捨てる（届いた知らせは poll で読むので、ここで読まないと「待った」に数えてしまう）
        while self
            .queue
            .front()
            .is_some_and(|q| q.ping || q.pre.is_some())
        {
            let n = self.queue.len();
            if self.pump().is_some() || self.queue.len() == n {
                break;
            }
        }
        if self.queue.front().is_some_and(|q| q.ping) {
            self.behind_warm += 1;
        }
        let pend = Pending {
            text: text.to_string(),
            tries: 0,
            fast: self.first && self.opts.fast_first,
            ping: false,
            pre: None,
        };
        let line = self.line_for(&pend);
        self.queue.push_back(pend);
        if self.queue.len() == 1 {
            self.head_since = Some(Instant::now());
        }
        if let Some(p) = self.proc.as_mut() {
            if p.ready {
                if let Err(e) = p.send(&line) {
                    // 次の pump で立て直す
                    self.last_error = Some(e);
                }
            }
        }
        Ok(())
    }

    fn poll(&mut self) -> VoiceChunk {
        if self.parked {
            return VoiceChunk::default();
        }
        if let Some(c) = self.pump() {
            return c;
        }
        VoiceChunk::default()
    }

    fn status(&self) -> Option<String> {
        let state = if self.parked {
            "夜間停止"
        } else if self.dead {
            "止まった"
        } else if self.is_ready() {
            if self.queue.is_empty() {
                "待機"
            } else {
                "作っている"
            }
        } else {
            "読み込み中"
        };
        Some(format!("Irodori {state}（作れた {}・作れなかった {}・立て直し {}・温め {}・温めの後ろで待った {}・先作りを休んだ {}・もう一度立てた {}）", self.ok, self.failed, self.restarts, self.warmed, self.behind_warm, self.prepare_pauses, self.revived))
    }

    fn take_error(&mut self) -> Option<String> {
        self.last_error.take()
    }

    fn set_first(&mut self, first: bool) {
        self.first = first;
    }

    fn park(&mut self) -> Result<(), String> {
        IrodoriVoice::park(self)
    }
    fn resume(&mut self) -> Result<(), String> {
        IrodoriVoice::resume(self)
    }
    fn is_parked(&self) -> bool {
        self.parked
    }
    fn park_settled(&self) -> bool {
        IrodoriVoice::park_settled(self)
    }

    fn warm(&mut self) -> bool {
        if self.parked {
            return false;
        }
        self.maybe_revive();
        // r130: 前の温め・前もって作る声の返事が届いていれば先に読む。待っている間は声を読まないので、
        // 読まないと夜の窓（前もって作る声を休む間）ずっと次の温めを頼めなかった
        if self.queue.iter().any(|q| q.ping || q.pre.is_some())
            && self.queue.iter().all(|q| q.ping || q.pre.is_some())
        {
            let _ = self.pump();
        }
        if !self.opts.warm_ping || self.dead || !self.is_ready() || !self.queue.is_empty() {
            return false;
        }
        let pend = Pending {
            text: "うん。".into(),
            tries: 0,
            fast: true,
            ping: true,
            pre: None,
        };
        let line = self.line_for(&pend);
        if let Some(p) = self.proc.as_mut() {
            if p.send(&line).is_ok() {
                self.queue.push_back(pend);
                self.head_since = Some(Instant::now());
                self.warmed += 1;
                return true;
            }
        }
        false
    }

    fn prepare(&mut self, piece: &str, style: Option<&str>, round: u32) -> bool {
        if self.opts.asr_paths.is_none()
            || self.dead
            || !self.is_ready()
            || !self.queue.is_empty()
            || self.prepare_pause_until.is_some_and(|t| Instant::now() < t)
        {
            return false;
        }
        let pend = Pending {
            text: piece.to_string(),
            tries: 0,
            fast: false,
            ping: false,
            pre: Some((
                style.unwrap_or(&self.caption).to_string(),
                self.seed + round as i64,
            )),
        };
        let line = self.line_for(&pend);
        match self.proc.as_mut().map(|p| p.send(&line)) {
            Some(Ok(())) => {
                self.queue.push_back(pend);
                self.head_since = Some(Instant::now());
                true
            }
            _ => false,
        }
    }

    fn prepare_idle(&mut self) -> bool {
        self.maybe_revive();
        // 前もって作る声・温めの声だけを待っているときだけ読む（ほかの返事は話している間に読む）
        if self.queue.iter().all(|q| q.ping || q.pre.is_some()) {
            let _ = self.pump();
        }
        !self.dead && self.is_ready() && self.queue.is_empty()
    }
}

/// 頼んで返事を待っている 1 件。
struct Pending {
    text: String,
    tries: u32,
    /// r18: 最初の区切り（長さの予測を飛ばす）
    fast: bool,
    /// r18: 温めるための声（鳴らさずに捨てる）
    ping: bool,
    /// r101: 前もって作る声（声の様子と seed）。仲立ちが聞き取りで選んでメモリの中に取っておく。返事は捨てる
    pre: Option<(String, i64)>,
}

/// 子の処理を立てる。「Text file busy」（起動用のファイルを別のスレッドが書いた直後など）のときだけ少し待って 5 回まで試す。
pub fn spawn_retry(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    let mut last = None;
    for _ in 0..5 {
        match cmd.spawn() {
            Ok(c) => return Ok(c),
            Err(e) if e.raw_os_error() == Some(26) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(30));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("立てられない")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn spoken_reads_names_in_katakana() {
        use super::spoken;
        assert_eq!(spoken("Claudeへの作業が終わったよ"), "クロードへの作業が終わったよ");
        assert_eq!(spoken("Claude Codeで直したよ"), "クロードコードで直したよ");
        assert_eq!(spoken("GEMINIとclaude"), "ジェミニとクロード");
        assert_eq!(spoken("Claudette"), "Claudette", "語の途中では替えない");
        assert_eq!(spoken("お薬の時間だよ。"), "お薬の時間だよ。");
    }
    use super::*;

    #[test]
    fn irodori_frames_are_read_in_memory() {
        let mut b = Vec::new();
        b.extend_from_slice(b"IRDR");
        b.extend_from_slice(b"IRDA");
        b.extend_from_slice(&48_000u32.to_le_bytes());
        b.extend_from_slice(&3u32.to_le_bytes());
        for x in [1i16, -2, 300] {
            b.extend_from_slice(&x.to_le_bytes());
        }
        b.extend_from_slice(b"IRDA");
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        let (tx, rx) = channel();
        read_irodori(std::io::Cursor::new(b), tx);
        let v: Vec<IrodoriMsg> = rx.try_iter().collect();
        assert!(matches!(v[0], IrodoriMsg::Ready));
        assert!(
            matches!(&v[1], IrodoriMsg::Audio { rate: 48_000, samples } if samples == &vec![1, -2, 300])
        );
        assert!(matches!(&v[2], IrodoriMsg::Audio { rate: 0, samples } if samples.is_empty()));
        assert!(matches!(v[3], IrodoriMsg::Closed(_)));
        assert_eq!(json_escape("a\"b\\c\n"), "a\\\"b\\\\c\\n");
    }

    // 偽の子（sh）: 48000 Hz・標本 3 つ（1, 2, 3）を返す
    const REPLY: &str = r"printf 'IRDA\200\273\000\000\003\000\000\000\001\000\002\000\003\000'";

    fn test_dir() -> std::path::PathBuf {
        // crate の target/ の中に置く（Mac では試しの場所の外に書かないため。OS の一時の置き場は使わない）
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"));
        target.join(format!("dc-r11-irodori-test-{}", std::process::id()))
    }

    /// 偽の子のスクリプトを 1 度にまとめて書く（他のテストが子を立てる間に書くと、書きかけのファイルを実行して
    /// 「Text file busy」になることがあるため。どのテストも子を立てる前にこれを呼ぶ）。
    fn script(name: &str) -> String {
        static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        let dir = test_dir();
        ONCE.get_or_init(|| {
            // 前の回の置き場は消す（自分の target/ の中だけ）
            if let Some(parent) = dir.parent() {
                if let Ok(rd) = std::fs::read_dir(parent) {
                    for e in rd.flatten() {
                        if e.file_name().to_string_lossy().starts_with("dc-r11-irodori-test-") {
                            let _ = std::fs::remove_dir_all(e.path());
                        }
                    }
                }
            }
            std::fs::create_dir_all(&dir).unwrap();
            let m = dir.join("crashed");
            let _ = std::fs::remove_file(&m);
            let m = m.to_string_lossy().to_string();
            let all = [
                ("ok.sh", format!("printf 'IRDR'\nwhile read l; do {REPLY}; done")),
                ("crash.sh", format!("if [ ! -e '{m}' ]; then : > '{m}'; printf 'IRDR'; read l; exit 3; fi\nprintf 'IRDR'\nwhile read l; do {REPLY}; done")),
                ("hang.sh", "printf 'IRDR'\nread l\nexec sleep 30".to_string()),
                // r18: 頼みの形で返す標本の数を変える（温め＝2、最初の区切り＝1、ほか＝3）
                ("kinds.sh", format!("printf 'IRDR'\nwhile read l; do case \"$l\" in *num_steps*) printf 'IRDA\\200\\273\\000\\000\\002\\000\\000\\000\\011\\000\\011\\000';; *est_duration*) printf 'IRDA\\200\\273\\000\\000\\001\\000\\000\\000\\007\\000';; *) {REPLY};; esac; done")),
                ("garbage.sh", "printf 'IRDRXXXX'\nexec sleep 30".to_string()),
                // r101: 前もって作る頼み（prerender）には 0 標本、ほかは 3 標本
                ("prep.sh", format!("printf 'IRDR'\nwhile read l; do case \"$l\" in *'\"prerender\":true}}') printf 'IRDA\\200\\273\\000\\000\\000\\000\\000\\000';; *) {REPLY};; esac; done")),
                // r101: 頼みに asr_pick:3 があり、Haas の場所が渡っていれば 1 標本、ほかは 3 標本
                ("pick.sh", format!("printf 'IRDR'\nwhile read l; do case \"$l:$IRODORI_ASR_LIB:$IRODORI_ASR_MODEL\" in *'\"asr_pick\":3}}:/l:/m') printf 'IRDA\\200\\273\\000\\000\\001\\000\\000\\000\\007\\000';; *) {REPLY};; esac; done")),
                // r15: 子に渡る環境変数を確かめる（自己参照の印と caption が期待どおりなら声、ちがえば 0 標本）
                ("env-sample.sh", format!("printf 'IRDR'\nwhile read l; do if [ \"$IRODORI_REF_MODE:$IRODORI_SELF_REF:$IRODORI_CAPTION:$IRODORI_REF_FILES:$IRODORI_REF_DIR\" = \"sample:1:落ち着いた声::\" ]; then {REPLY}; else printf 'IRDA\\000\\000\\000\\000\\000\\000\\000\\000'; fi; done")),
                ("env-files.sh", format!("printf 'IRDR'\nwhile read l; do if [ \"$IRODORI_REF_MODE:$IRODORI_SELF_REF:$IRODORI_CAPTION:$IRODORI_REF_FILES:$IRODORI_REF_DIR\" = \"sample:1:落ち着いた声:/r/a.mp3\n/r/b.mp3@0,5:/r\" ]; then {REPLY}; else printf 'IRDA\\000\\000\\000\\000\\000\\000\\000\\000'; fi; done")),
                ("env-self.sh", format!("printf 'IRDR'\nwhile read l; do if [ \"$IRODORI_REF_MODE:$IRODORI_SELF_REF:$IRODORI_CAPTION:$IRODORI_REF_FILES:$IRODORI_REF_DIR\" = \"self:1:落ち着いた声::\" ]; then {REPLY}; else printf 'IRDA\\000\\000\\000\\000\\000\\000\\000\\000'; fi; done")),
                ("env-none.sh", format!("printf 'IRDR'\nwhile read l; do if [ \"$IRODORI_REF_MODE:$IRODORI_SELF_REF:$IRODORI_CAPTION:$IRODORI_REF_FILES:$IRODORI_REF_DIR\" = \"none:0:落ち着いた声::\" ]; then {REPLY}; else printf 'IRDA\\000\\000\\000\\000\\000\\000\\000\\000'; fi; done")),
            ];
            for (n, body) in all {
                let p = dir.join(n);
                std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
                }
            }
        });
        dir.join(name).to_string_lossy().to_string()
    }

    fn alive(pid: u32) -> bool {
        Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn opts() -> IrodoriOptions {
        IrodoriOptions {
            request_timeout: Duration::from_millis(400),
            ready_timeout: Duration::from_secs(5),
            max_restarts: 3,
            exit_grace: Duration::from_millis(300),
            ..IrodoriOptions::default()
        }
    }

    /// 1 文を頼み、返事（または失敗）まで回す
    fn one(v: &mut IrodoriVoice, text: &str) -> VoiceChunk {
        v.begin(text).unwrap();
        let t = Instant::now();
        loop {
            let c = v.poll();
            if c.done {
                return c;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "終わらない");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// r18: 最初の区切りは長さの予測を飛ばす頼みになり、温めの声は鳴らさずに捨てる（次の文の返事と混ざらない）
    #[test]
    fn first_chunk_is_fast_and_warm_ping_is_discarded() {
        let s = script("kinds.sh");
        let mut v = IrodoriVoice::spawn_with(&s, "c", opts()).unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        v.set_first(true);
        assert_eq!(one(&mut v, "最初").samples.len(), 1);
        v.set_first(false);
        assert_eq!(one(&mut v, "次").samples.len(), 3);
        v.warm();
        assert_eq!(v.warmed, 1);
        v.warm(); // 返事を待っている間は温めない
        assert_eq!(v.warmed, 1);
        let c = one(&mut v, "温めの後");
        assert_eq!(c.samples, vec![1, 2, 3]);
        assert_eq!(v.behind_warm, 1);
        // 温めの声が届いた後に頼めば、待ったには数えない
        v.warm();
        std::thread::sleep(Duration::from_millis(500)); // 偽の子はすぐ返す
        let c = one(&mut v, "届いた後");
        assert_eq!(c.samples, vec![1, 2, 3]);
        assert_eq!((v.warmed, v.behind_warm), (2, 1));
        // 切ると、どちらも普通の頼み
        let mut v = IrodoriVoice::spawn_with(
            &s,
            "c",
            IrodoriOptions {
                fast_first: false,
                warm_ping: false,
                ..opts()
            },
        )
        .unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        v.set_first(true);
        assert_eq!(one(&mut v, "最初").samples.len(), 3);
        v.warm();
        assert_eq!(v.warmed, 0);
    }

    /// r130: 待っている間（声を読まない間）でも、前の温めの返事が届いていれば読んでから次を温める
    #[test]
    fn r130_warm_again_after_the_last_ping_answered_while_idle() {
        let s = script("kinds.sh");
        let mut v = IrodoriVoice::spawn_with(&s, "c", opts()).unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        assert!(v.warm());
        std::thread::sleep(Duration::from_millis(500)); // 偽の子はすぐ返す。poll はしない
        assert!(v.warm(), "届いた温めの返事を読んで、次を頼む");
        std::thread::sleep(Duration::from_millis(500));
        assert!(v.warm());
        assert_eq!(v.warmed, 3);
        std::thread::sleep(Duration::from_millis(500));
        let c = one(&mut v, "朝の一言");
        assert_eq!(c.samples, vec![1, 2, 3]);
        assert_eq!(v.behind_warm, 0, "温めの返事は届いた後なので待っていない");
    }

    /// r101: 前もって作る頼みは、空いているときだけ 1 つずつ出し、返事は捨てる（後の返事と混ざらない）
    #[test]
    fn prepare_is_one_at_a_time_and_its_answer_is_dropped() {
        let s = script("prep.sh");
        let o = IrodoriOptions {
            fast_first: false,
            warm_ping: false,
            asr_paths: Some(("/l".into(), "/m".into())),
            ..opts()
        };
        let mut v = IrodoriVoice::spawn_with(&s, "c", o.clone()).unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        assert!(v.prepare_idle());
        assert!(v.prepare("👂一つめ。", Some("ささやく"), 2));
        assert!(
            !v.prepare("👂二つめ。", Some("ささやく"), 2),
            "待っている間は頼まない"
        );
        // 前もって作る頼みの返事を待たずに、ふだんの返事を頼んでも、届くのはふだんの返事
        assert_eq!(one(&mut v, "ふだん").samples, vec![1, 2, 3]);
        assert!(v.prepare("👂二つめ。", Some("ささやく"), 0));
        let t = Instant::now();
        while !v.prepare_idle() {
            assert!(t.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(v.ok, 1);
        // r105: 休んでいる間は頼まない
        v.pause_prepare();
        assert!(!v.prepare("👂三つめ。", Some("ささやく"), 0));
        v.prepare_pause_until = None;
        assert!(v.prepare("👂三つめ。", Some("ささやく"), 0));
        // Haas の場所が無ければ頼まない
        let mut v = IrodoriVoice::spawn_with(
            &s,
            "c",
            IrodoriOptions {
                asr_paths: None,
                ..o
            },
        )
        .unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        assert!(!v.prepare("👂一つめ。", Some("ささやく"), 0));
    }

    /// r101: 声の様子を替えている間（おやすみモード）だけ、頼みに asr_pick を付け、子に Haas の場所を渡す
    #[test]
    fn story_style_asks_for_an_asr_pick() {
        let s = script("pick.sh");
        let o = IrodoriOptions {
            fast_first: false,
            warm_ping: false,
            asr_pick: 3,
            asr_paths: Some(("/l".into(), "/m".into())),
            ..opts()
        };
        let mut v = IrodoriVoice::spawn_with(&s, "c", o.clone()).unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        assert_eq!(one(&mut v, "ふだん").samples.len(), 3);
        v.set_style(Some("ささやく声"));
        assert_eq!(one(&mut v, "お話").samples.len(), 1);
        v.set_style(None);
        assert_eq!(one(&mut v, "戻した").samples.len(), 3);
        // 既定（1）なら付けない
        let mut v = IrodoriVoice::spawn_with(&s, "c", IrodoriOptions { asr_pick: 1, ..o }).unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        v.set_style(Some("ささやく声"));
        assert_eq!(one(&mut v, "お話").samples.len(), 3);
    }

    #[test]
    fn normal_child_answers_and_is_gone_after_drop() {
        let s = script("ok.sh");
        let mut v = IrodoriVoice::spawn_with(&s, "c", opts()).unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        for _ in 0..3 {
            let c = one(&mut v, "はい。");
            assert_eq!((c.rate, c.samples.clone()), (48_000, vec![1, 2, 3]));
        }
        assert_eq!((v.ok, v.failed, v.restarts), (3, 0, 0));
        let pid = v.pid().unwrap();
        drop(v);
        assert!(!alive(pid), "子が残っている");
    }

    #[test]
    fn crash_once_is_restarted_and_the_text_is_retried() {
        let s = script("crash.sh");
        // r130: 試験を並べて走らせると、子が終わったのに気付く前に 0.4 秒の時間切れになることがあった
        // （立て直しは同じだが理由の文が変わる）。終わりで気付くのを確かめるので、時間切れは長くする
        let o = IrodoriOptions {
            request_timeout: Duration::from_secs(5),
            ..opts()
        };
        let mut v = IrodoriVoice::spawn_with(&s, "c", o).unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        let first_pid = v.pid().unwrap();
        let c = one(&mut v, "こんにちは。");
        assert_eq!(c.samples, vec![1, 2, 3]);
        assert_eq!((v.ok, v.failed, v.restarts), (1, 0, 1));
        assert!(v.events[0].contains("終わった"), "{:?}", v.events);
        assert!(!alive(first_pid));
        let c = one(&mut v, "もう一度。");
        assert_eq!(c.samples, vec![1, 2, 3]);
    }

    #[test]
    fn hang_times_out_then_gives_up_on_that_text() {
        let s = script("hang.sh");
        let mut v = IrodoriVoice::spawn_with(&s, "c", opts()).unwrap();
        v.wait_ready(Duration::from_secs(5)).unwrap();
        let p1 = v.pid().unwrap();
        let t = Instant::now();
        let c = one(&mut v, "とまる。");
        assert!(c.samples.is_empty() && c.done);
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!((v.ok, v.failed, v.restarts), (0, 1, 2));
        assert!(v.take_error().unwrap().contains("作れなかった"));
        assert!(!alive(p1));
        let p3 = v.pid().unwrap();
        drop(v);
        assert!(!alive(p3));
    }

    #[test]
    fn broken_output_stops_after_max_restarts() {
        let s = script("garbage.sh");
        let mut v = IrodoriVoice::spawn_with(&s, "c", opts()).unwrap();
        let t = Instant::now();
        let mut ends = 0;
        while !v.dead && t.elapsed() < Duration::from_secs(10) {
            if v.queue.is_empty() {
                let _ = v.begin("あ。");
            }
            if v.poll().done {
                ends += 1;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(v.dead);
        assert!(ends >= 1);
        assert_eq!(v.restarts, 3);
        assert!(v.begin("い。").is_err());
        assert!(v.pid().is_none());
    }

    #[test]
    fn stopped_voice_is_started_again_later_and_restarts_are_recounted() {
        // r105: 止めてから時間がたてば立て直す（その頼みは代わりの声）。前の立て直しから時間がたてば数え直す
        let s = script("garbage.sh");
        let mut v = IrodoriVoice::spawn_with(&s, "c", opts()).unwrap();
        let t = Instant::now();
        while !v.dead && t.elapsed() < Duration::from_secs(10) {
            if v.queue.is_empty() {
                let _ = v.begin("あ。");
            }
            v.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(v.dead);
        assert!(v.begin("い。").is_err());
        assert!(v.pid().is_none(), "すぐには立て直さない");
        v.dead_at = Some(Instant::now() - REVIVE_AFTER - Duration::from_secs(1));
        assert!(v.begin("う。").is_err(), "立てた回の頼みは代わりの声");
        assert!(!v.dead && v.pid().is_some() && v.restarts == 0 && v.revived == 1);
        // 前の立て直しが古ければ、次の失敗は 1 回目に数える
        v.restarts = 2;
        v.last_restart = Some(Instant::now() - RESTART_RESET - Duration::from_secs(1));
        v.fail("確かめ".into());
        assert_eq!(v.restarts, 1);
    }

    #[test]
    fn ref_mode_files_and_caption_are_passed_to_the_child() {
        // 期待の値は子（偽のスクリプト）の側で比べる。ちがえば 0 標本が返る
        type Case = (
            RefMode,
            Vec<String>,
            Option<String>,
            &'static str,
            &'static str,
        );
        let cases: [Case; 4] = [
            (
                RefMode::Sample,
                vec![],
                None,
                "env-sample.sh",
                "サンプルの声",
            ),
            (
                RefMode::Sample,
                vec!["/r/a.mp3".into(), "/r/b.mp3@0,5".into()],
                Some("/r".into()),
                "env-files.sh",
                "2 ファイル",
            ),
            (RefMode::SelfRef, vec![], None, "env-self.sh", "自己参照"),
            (RefMode::None, vec![], None, "env-none.sh", "参照の声なし"),
        ];
        for (mode, files, dir, name, label) in cases {
            let s = script(name);
            let o = IrodoriOptions {
                ref_mode: mode,
                ref_files: files,
                ref_dir: dir,
                ..opts()
            };
            let mut v = IrodoriVoice::spawn_with(&s, "落ち着いた声", o).unwrap();
            v.wait_ready(Duration::from_secs(5)).unwrap();
            let c = one(&mut v, "はい。");
            assert_eq!(c.samples, vec![1, 2, 3], "{mode:?}");
            assert!(v.name().contains(label), "{}", v.name());
        }
        assert_eq!(IrodoriOptions::default().ref_mode, RefMode::Sample);
    }

    #[test]
    fn missing_launcher_is_an_error() {
        let _ = script("ok.sh");
        assert!(IrodoriVoice::spawn_with("/nonexistent/dc-r11-launcher", "c", opts()).is_err());
    }
}

#[cfg(test)]
mod melt_env_tests {
    #[test]
    fn melt_flags_turn_on_the_speaker_check_only_when_used() {
        let mut o = super::IrodoriOptions::default();
        // r27: 既定は作り直しオン（話者の近さも測る）
        let e = super::melt_env(&o);
        assert!(
            e.contains(&("IRODORI_MELT_RETRY", "1".into()))
                && e.contains(&("IRODORI_SPK_CHECK", "1".into()))
        );
        o.melt_retry = false;
        let e = super::melt_env(&o);
        assert!(!e.iter().any(|(k, _)| *k == "IRODORI_SPK_CHECK"));
        assert!(e.contains(&("IRODORI_MELT_PICK", "1".into())));
        o.melt_pick = 3;
        let e = super::melt_env(&o);
        assert!(
            e.contains(&("IRODORI_MELT_PICK", "3".into()))
                && e.contains(&("IRODORI_SPK_CHECK", "1".into()))
        );
        o.melt_pick = 1;
        o.melt_retry = true;
        let e = super::melt_env(&o);
        assert!(
            e.contains(&("IRODORI_MELT_RETRY", "1".into()))
                && e.contains(&("IRODORI_SPK_CHECK", "1".into()))
        );
    }
}

#[cfg(test)]
mod split_min_tests {
    #[test]
    fn split_min_default_is_eight() {
        assert_eq!(super::IrodoriOptions::default().split_min_chars, 8);
        // 8 にすると「いいね、」（4 字）は次とつながる
        let s = crate::voice::SentenceSplit::<Box<dyn crate::voice::VoiceSource>>::split(
            "いいね、お茶にしよう。",
            8,
            true,
        );
        assert_eq!(s, vec!["いいね、お茶にしよう。"]);
    }
}

#[cfg(test)]
mod end_bang_tests {
    #[test]
    fn end_bang_is_off_by_default() {
        assert!(!super::IrodoriOptions::default().end_bang);
        assert!(!super::IrodoriOptions::default().end_bang_on_cut);
    }

    #[test]
    fn tail_clean_defaults_preserve_existing_behavior() {
        let o = super::IrodoriOptions::default();
        assert!(o.split_comma);
        assert!(o.tail_clean.is_none());
        assert!(!o.tail_retry);
    }
}
