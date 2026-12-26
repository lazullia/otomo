//! 設定の型（`Config`・`LiveCfg`・`WindowCfg`・`WebCfg`・`ExtCfg`・`InboxCfg`）と結果（`RunResult`）

use super::*;

pub struct WindowCfg {
    pub model: PathBuf,
    /// 公式 Core のライブラリ（r8 から 2D モデルは Core だけで読む。無ければ窓を開かない）
    pub core: Option<PathBuf>,
    pub idle: Option<PathBuf>,
    pub w: usize,
    pub h: usize,
    pub framing: Framing,
    pub shrink: u32,
    /// ゆらぎ（呼吸・頭と体の揺れ・うなずき。髪・尻尾の物理の入力になる）
    pub ambient: bool,
    /// r53: 口の開きを鳴らしている声の強さから 3 段で決める（`--mouth-voice-level`。既定オフで、母音の口の形のまま）
    pub mouth_voice_level: bool,
    /// r92: 窓の出し方（iPad の Sidecar などに置くため。既定は今までどおり）
    pub look: WindowLook,
    /// r96: 窓の絵をブラウザに流す（既定オフ）
    pub web: Option<WebCfg>,
    /// r150: 背景の絵（`--background-dir`。既定 None で今までどおりの単色）
    pub background: Option<crate::backdrop::BackdropCfg>,
    pub fps: u32,
    pub idle_fps: u32,
    pub threads: usize,
    pub idle_threads: usize,
}

pub const DEFAULT_WINDOW_FPS: u32 = 30;

pub const DEFAULT_WINDOW_IDLE_FPS: u32 = 15;

pub fn parse_window_idle_fps(v: &str) -> Option<u32> {
    v.trim().parse().ok().filter(|n| (0..=60).contains(n))
}

pub const DEFAULT_WINDOW_THREADS: usize = 4;

pub const DEFAULT_WINDOW_IDLE_THREADS: usize = 1;

pub fn parse_window_threads(v: &str) -> Option<usize> {
    v.trim().parse().ok().filter(|n| (1..=16).contains(n))
}

pub fn parse_window_fps(v: &str) -> Option<u32> {
    v.trim().parse().ok().filter(|n| (1..=60).contains(n))
}

/// r96: `--web-view`
#[derive(Debug, Clone)]
pub struct WebCfg {
    pub addr: String,
    pub fps: u32,
    pub quality: f64,
    /// 合言葉のファイル（無ければ作る。0600）
    pub token_file: Option<PathBuf>,
    /// r104: おやすみモードの声を、頁で聞いている iPad から鳴らす（Mac のスピーカーは無音。`--web-view-story-audio`）
    pub story_audio: bool,
    /// 3D フロントエンド向け: `/audio` に聞き手がつながっている間は通常会話を含む全ての声を流す（`--web-view-all-audio`）
    pub all_audio: bool,
    pub memory: bool,
}

impl Default for WebCfg {
    fn default() -> Self {
        Self {
            addr: String::new(),
            fps: 15,
            quality: 0.75,
            token_file: None,
            story_audio: false,
            all_audio: false,
            memory: false,
        }
    }
}

/// r92: 窓の出し方（`--window-resizable`・`--window-borderless`・`--window-topmost`・`--window-pos X,Y`）
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WindowLook {
    /// 大きさを変えられる（描く大きさ `--size` は変えず、縦横比を保って広げる。全画面にもできる）
    pub resizable: bool,
    /// 枠・題を出さない
    pub borderless: bool,
    /// いつも手前に出す
    pub topmost: bool,
    /// 窓の左上の位置（画面の座標。iPad は Mac の画面の右や左に並ぶ）
    pub pos: Option<(isize, isize)>,
    /// r95: 2 枚目の画面（iPad の Sidecar など）が現れたらそこへ移し、消えたら元へ戻す（`--window-follow-extra`）
    pub follow_extra: bool,
}

#[cfg(feature = "live2d")]
impl WindowLook {
    pub fn options(&self) -> WindowOptions {
        WindowOptions {
            resize: self.resizable,
            scale_mode: if self.resizable {
                minifb::ScaleMode::AspectRatioStretch
            } else {
                WindowOptions::default().scale_mode
            },
            borderless: self.borderless,
            title: !self.borderless,
            topmost: self.topmost,
            ..WindowOptions::default()
        }
    }
}

/// 1 回分の入力。
pub enum Input {
    /// 文をそのまま声の作り手に渡す（聞き取りなし）
    Text(String),
    /// 聞き取った文として渡し、返事を考えさせる（聞き取りを飛ばす。`companion chat`）
    Heard(String),
}

pub struct Config {
    pub inputs: Vec<Input>,
    pub gap_ms: u64,
    /// r21: 最初の区切りの声が短いとき、出し始めを最大この時間（ms）待つ（次の区切りが間に合わず文と文の間に隙間ができるのを防ぐ）。0 で待たない
    pub hold_first_ms: u64,
    /// r22: 待つ時間を、次の区切りの字数と最近の生成の実績から見積もる（`hold_first_ms` より先に使う。上限は `HOLD_ADAPTIVE_MAX_MS`）
    pub hold_adaptive: bool,
    /// r22: 見積もりの待ちの余裕と上限（ms。既定 `HOLD_MARGIN_MS`・`HOLD_ADAPTIVE_MAX_MS`）
    pub hold_margin_ms: u64,
    /// r23b: 終わりが切れている区切りの最後をこの長さ（ms）で下げる。0 で下げない。コマンドの既定は 50（`--tail-fade 0` で戻す）
    pub tail_fade_ms: u32,
    pub hold_max_ms: u64,
    /// r116（r41-6 の残り）: 外のイベントの一言（朝の一言・おかえりなど）は、区切りを全部作り終えてから 1 つの声で鳴らす
    /// （文の間が空いて離れた 2 文に聞こえないように。`voice::Gather`）。話しかけへの返事には使わない。
    /// コマンドの既定はオン（`--no-ext-voice-gather` で今までどおり作ったそばから鳴らす）
    pub ext_voice_gather: bool,
    /// r133: 話しかけをこの回数終えるごとに、区間の遅れ（p50・p95）を記録に 1 行出す。0 で出さない（終わりのまとめだけ）。
    /// コマンドの既定は 0（`--latency-every N`）
    pub latency_every: u64,
    /// r136: 出口のバッファの大きさ（フレーム）を cpal に頼む（`BufferSize::Fixed`）。None なら今までどおり `BufferSize::Default`。
    /// 機器の範囲に収め、作れなければ既定に戻す。コマンドの既定は None（`--out-buffer-frames N`）
    pub out_buffer_frames: Option<u32>,
    /// r167: 起動時に音の出口を開く（一部のスピーカーは開いたときに機械音を出す）。既定は false（最初の声のときに開く）。
    /// `--startup-test-tone` でオン。
    pub startup_test_tone: bool,
    /// r180: 音の出口の機器を開かない（`--audio-null`。確かめ用）。既定は false
    pub audio_null: bool,
    /// r141: 次の文の声がまだ届かず間が空きそうなとき、今の文の終わりをこの速さ（0.85〜1.0 未満）で延ばす（`gap_stretch`）。
    /// None なら延ばさない（今までどおり）。コマンドの既定は None（`--gap-stretch`、`--gap-stretch-ratio R`）
    pub gap_stretch: Option<f32>,
    pub window: Option<WindowCfg>,
    /// 声の出口を先に開いておく標本化周波数（声の作り手が別の値を返したら開き直す）
    pub expect_rate: u32,
    /// 母音の取り出しの設定（準備のときに声の作り手の合わせ用の文から作る）
    pub vowel: desk_companion_proto::vowel::VowelConfig,
    /// r17: 常駐（マイクで待ち続ける）。無ければ入力を回し終えて終わる
    pub live: Option<LiveCfg>,
    /// r48: 記憶の段階 1（`--memory-dir` と `--memory-daily`。無ければ r47 までとバイト単位で同じ）
    pub memory: Option<crate::memory::Memory>,
    /// r84: 今日の日付・時刻・場所を添える（無ければ添えない）
    pub context: Option<crate::context::Context>,
    /// r85: 天気予報（`--weather`。無ければ添えない）
    pub weather: Option<crate::weather::Weather>,
    /// r103: 今日の予定のファイル（`--morning-agenda`、cal-bridge の `agenda` が書く）。朝の一言のときだけ読む
    pub morning_agenda: Option<std::path::PathBuf>,
    /// r110: 話しかけで予定・メールを聞かれたら、今日の予定と今日届いたメールの知らせの数を添える（`--ask-mailcal`。無ければ添えない）
    pub mailcal: Option<crate::mailcal::MailCal>,
    /// r105: 待っている間（話していない・お話を読んでいない）、この秒ごとに重みを温める頼みを送る（0 で送らない）。
    /// しばらく頼まないと llama-server の重みがメモリから外れ、次の 1 回が 4〜6 秒遅れる（帰ってきたときの一言が間に合わない）
    pub llm_keep_warm_s: u64,
    /// r156: 眠い時間帯（`--sleepy-hours HH:MM-HH:MM`。既定 None で今までどおり）
    pub sleepy_hours: Option<crate::mood::SleepyHours>,
    /// r158: Claude / Gemini への作業の頼み（`--task-ask`・`--task-queue DIR`。既定 None で頼みを横取りしない）
    pub task_ask: Option<crate::task_ask::TaskAsk>,
    /// r159: iPad の頁で選んだ台本をその場で読む（`--script-read`。既定 None で頁に「読む」を出さない）
    pub script_read: Option<crate::script_read::ScriptRead>,
    /// r161: 聞き取った文を手元の LLM で瞬間的に直す（`--asr-fix`。既定 None で、聞き取りの結果をそのまま使う）
    pub asr_fix: Option<crate::asr_fix::AsrFix>,
}

/// r17: 常駐の設定。
pub struct LiveCfg {
    /// 無ければ（マイクがつながっていない）、待っている間に 3 秒ごとに開き直す
    pub mic: Option<LiveMic>,
    pub ep: EndpointConfig,
    /// この回数だけ答えたら終わる（測定用。無ければ窓を閉じるまで）
    pub max_turns: Option<usize>,
    /// r18: 作業の結果の知らせ（無ければ読まない）
    pub inbox: Option<InboxCfg>,
    /// r19: 呼びかけとボタン（`on` が false なら r18 までと同じく、いつも答える）
    pub wake: crate::wake::WakeGate,
    /// r19: 確かめ用。この回目の待ちに入ったときにボタンを押したことにする（`--sim-button 2,4`）
    pub sim_button: Vec<usize>,
    /// r20: 確かめ用。窓のキー F・M を押したことにする（`--sim-keys F@09:00,M@sound2`）
    pub sim_keys: Vec<(crate::notice::GateKey, crate::notice::SimAt)>,
    /// r36: 外からのイベントの入口（`--ext-events`。無ければ従来どおり）
    pub ext: Option<ExtCfg>,
    /// r45: 短すぎる聞き取り（相づち・フィラー・記号だけ）でターンを起こさない（`--drop-trivial-utterance`。無ければ従来どおり）
    pub drop_trivial: Option<crate::trivial::Mode>,
    /// r46: 上に声の長さ・強さを併用する（`--trivial-acoustic`。無ければ r45 と同じく文字だけ）
    pub trivial_acoustic: Option<crate::trivial::Acoustic>,
    /// r54: 割り込み（`--barge-in`。無ければ従来どおり、話している間と gap の間はマイクを止めたまま）
    pub barge_in: Option<crate::barge::BargeIn>,
    /// r55: 決めた時刻に 1 日 1 回のラジオふうの一言（`--radio-briefing`。無ければ従来どおり）
    pub radio: Option<crate::radio::Radio>,
    /// r155: 夜に 1 日 1 回のふりかえりの一言（`--evening-recap`。無ければ従来どおり）
    pub evening: Option<crate::evening::EveningRecap>,
    /// r97: おやすみモード（`--story`。無ければ従来どおり）
    pub story: Option<crate::story::Story>,
    /// r77: 話し終えを早く当てる（`--early-end`。中身は途中らしいときの話し終えまでの黙り ms。無ければ従来どおり）。
    /// 下見するまでの黙りは `ep.early_ms`
    pub early_end: Option<u64>,
    /// r77: つなぎの言葉（`--filler`。無ければ従来どおり）
    pub fillers: Option<Fillers>,
    /// r78: 先回りの返事（`--early-reply`、`--early-end` と併せて使う）。下見が「どちらでもない」とき、話し終えを待つ間に
    /// 下見の文で LLM に頼み始め、話し終えの聞き取りが同じ文ならその返事を使う
    pub early_reply: bool,
    /// r99: 窓の中の切れ端に返事をせず、次の話につなぐ（`--hold-fragments`）。話している間の切れ端では止まらない
    pub hold_fragments: bool,
    /// r100: 返事の頼みに添える前のやり取りの組の数（`--llm-history N`。0 で添えない＝従来どおり）
    pub llm_history: usize,
    /// r79: 割り込みと相づちの聞き分け（`--barge-backchannel`、`--barge-in` と併せて使う。無ければ r54 と同じく、強い声ですぐ止める）
    pub barge_bc: Option<crate::barge::Backchannel>,
    /// r135（r80 を置き換え）: 聞いている間のあいづち（既定オン。`--no-backchannel` で None、そのときは従来どおり黙って聞く）。
    /// 使うときは `ep.breath_ms` も入れる（息継ぎの知らせ）
    pub listen_bc: Option<Backchannel>,
    /// r81: 裏に任せる調べもの（`--delegate-search CMD`。無ければ従来どおり、調べての頼みも LLM がそのまま答える）
    pub delegate: Option<crate::delegate::Delegate>,
    /// r107: ポモドーロ（既定オン。`--no-pomodoro` で None、そのときは従来どおり。F も集中中の切り替えのまま）
    pub pomodoro: Option<crate::pomodoro::Pomodoro>,
    /// r144: 声のタイマー（既定オン。`--no-voice-timer` で None）
    pub timer: Option<crate::timer::VoiceTimer>,
    /// 夜のお薬の飲み忘れ防止（`--medicine`、既定オフ）
    pub medicine: Option<crate::medicine::Medicine>,
    /// 声で決める時刻の差し替え（お薬・ラジオの一言の明日の分。既定オン、`--no-voice-schedule` で None）
    pub schedule: Option<crate::schedule::Overrides>,
    /// r109: Grok Bot のまとめ（`--grokbot-digest`。無ければ従来どおり）。朝の一言に high の題名、ラジオの一言に残りの要約
    pub grokbot: Option<crate::grokbot::Digest>,
    /// r132: マイクの流れが止まったら既定の入力を開き直す（既定オン。`--no-mic-reopen` で外す）
    pub mic_reopen: bool,
    /// r166: 夜間に Irodori と shiori-bert を入れ替えて話題を区切る（`--shiori-night`。無ければ従来どおり）
    pub shiori_night: Option<crate::shiori_night::ShioriNight>,
    /// 音楽（`--music`、既定オフ）。無ければ声の頼みも、聞いている間の下げもしない
    pub music: Option<crate::music::Music>,
    /// 毒の強さ（`--tone`、既定オフ）。声の「毒多めでいいよ」などで替える
    pub tone: Option<crate::tone::Tone>,
    pub touch: Option<crate::touch::Touch>,
    pub heard_doubt: Option<crate::heard_doubt::HeardDoubt>,
    pub room_watch: Option<crate::vision::RoomWatch>,
}

/// r36: 外からのイベント（`--ext-events`）の設定。
pub struct ExtCfg {
    pub inlet: crate::ext::Inlet,
    pub gate: crate::ext::Gate,
    /// 時計（夜間の無音・1 時間の上限・TTL。`--sim-clock` で確かめられる）
    pub clock: crate::notice::Clock,
    /// r37: 発話の記録（`--ext-log`。無ければ書かない）
    pub log: Option<crate::ext::ExtLog>,
    /// r117: 夜間の無音の間のメールの知らせを取っておく（`--ext-night-mail-hold`。無ければ今までどおり捨てる）
    pub night_mail: Option<crate::nightmail::NightMail>,
    /// r153: `sitting_long` にポモドーロのひとことを添えた最後の日付（`YYYY-MM-DD`。メモリの中だけ）
    pub sitting_long_hint_day: Option<String>,
    /// 席に着いた・戻ってきた（seat / return / morning）最後の時刻（ext の時計）。お薬の一言が取る
    pub arrived: Option<i64>,
}

impl ExtCfg {
    /// r117: 夜間の無音の間に届いたメールの知らせなら、捨てずに取っておく（取っておいたら true）。
    /// 記録には種類と件数だけ（呼び名は出さない）。`--ext-log` には reason "held"（result は dropped のまま。まだ話していない）
    pub(super) fn hold_night_mail(
        &mut self,
        t: i64,
        e: &crate::ext::ExtEvent,
        log: &mut Logger,
    ) -> bool {
        let (Some(nm), Some(q)) = (self.night_mail.as_mut(), self.gate.policy.quiet) else {
            return false;
        };
        let mut notes = Vec::new();
        let held = nm.hold(t, &q, &e.source, &e.kind, &e.value, &mut notes);
        notes.into_iter().for_each(|n| log.line(n));
        if !held {
            return false;
        }
        let h = nm.held().cloned().unwrap_or_default();
        log.line(format!(
            "外のイベントを夜の分として取っておいた（{}。{} の朝の分: 新着 {} 件・怪しい {} 件・呼び名 {} 人、r117）",
            e.kind,
            h.day,
            h.new,
            h.suspicious,
            h.names.len()
        ));
        if let Some(l) = self.log.as_mut() {
            l.write(t, e, "held", None);
        }
        true
    }

    /// r37: 捨てたことを記録に残す（`--ext-log` があれば）。
    /// r117: 夜間の無音で捨てるメールの知らせは、`--ext-night-mail-hold` なら取っておく
    pub(super) fn dropped(
        &mut self,
        t: i64,
        e: &crate::ext::ExtEvent,
        why: &str,
        log: &mut Logger,
    ) {
        if crate::ext::reason_code(why) == "quiet" && self.hold_night_mail(t, e, log) {
            return;
        }
        log.line(format!("外のイベントを捨てた（{}: {why}）", e.kind));
        if let Some(l) = self.log.as_mut() {
            l.write(t, e, crate::ext::reason_code(why), None);
        }
    }

    /// r36: 入口に届いた行を受け取り、待ち行列に入れる（忙しい間は期限切れを捨てるだけ）。
    /// `talk_end` が変わったら、それを最後のやり取りの時刻（ext の時計）として覚える
    #[allow(clippy::too_many_arguments)]
    pub(super) fn intake(
        &mut self,
        talk_end: u64,
        seen_talk_end: &mut u64,
        last_talk: &mut Option<i64>,
        mut radio: Option<&mut crate::radio::Radio>,
        mut evening: Option<&mut crate::evening::EveningRecap>,
        mut mailcal: Option<&mut crate::mailcal::MailCal>,
        log: &mut Logger,
    ) {
        let t = self.clock.now();
        if talk_end != *seen_talk_end {
            *seen_talk_end = talk_end;
            *last_talk = Some(t);
        }
        for r in self.inlet.poll() {
            match r {
                Ok(ev) => {
                    // r55: ラジオの一言の材料に件数だけ数える（捨てるものも）
                    if let Some(rd) = radio.as_deref_mut() {
                        let rt = rd.clock.now();
                        rd.saw(rt, &ev.source, &ev.kind);
                    }
                    // r155: 夜のふりかえりの材料に件数だけ数える（本文・件名は持たない）
                    if let Some(ev_recap) = evening.as_deref_mut() {
                        let et = ev_recap.clock.now();
                        ev_recap.saw(et, &ev.source, &ev.kind);
                    }
                    // r110: 今日届いたメールの知らせを数える（件数と登録した送り主の呼び名だけ。捨てるものも）
                    if let Some(mc) = mailcal.as_deref_mut() {
                        mc.saw(t, &ev.source, &ev.kind, &ev.value);
                    }
                    if matches!(ev.kind.as_str(), "return" | "morning")
                        || (ev.kind == "seat" && ev.value != "off")
                    {
                        self.arrived = Some(t);
                    }
                    log.line(format!(
                        "外のイベントが来た（{}、{}、{}、値 {}、優先度 {:?}、{}）",
                        ev.source,
                        ev.kind,
                        ev.entity,
                        ev.value,
                        ev.priority,
                        self.clock.hhmm(t)
                    ));
                    // r117: 夜間の無音の中に届いたメールの知らせは、待ち行列に入れずに取っておく
                    // （会話の後の軽いものや待ちの期限切れで捨てないように。無音の例外の kind は今までどおり）
                    if self.night_mail.is_some()
                        && !self.gate.policy.quiet_exempt.iter().any(|k| k == &ev.kind)
                        && self.gate.policy.quiet.is_some_and(|q| {
                            q.contains(
                                ((t + self.gate.policy.offset_s).rem_euclid(crate::notice::DAY_S)
                                    / 60) as u32,
                            )
                        })
                        && self.hold_night_mail(t, &ev, log)
                    {
                        continue;
                    }
                    match self.gate.offer(ev, t, *last_talk) {
                        Some(crate::ext::Verdict::Dropped(e, why)) => self.dropped(t, &e, why, log),
                        Some(crate::ext::Verdict::Context(e)) => log.line(format!(
                            "部屋の様子（{}、{}）。暗い間の方針 {:?}、今は{}",
                            e.entity,
                            e.value,
                            self.gate.policy.dark,
                            if self.gate.is_dark() {
                                "暗い"
                            } else {
                                "明るい"
                            }
                        )),
                        _ => {}
                    }
                }
                Err(e) => log.line(format!("外のイベントの行を捨てた（{e}）")),
            }
        }
        if self.gate.queued() > 0 {
            let (_, dropped) = self.gate.take(t, true);
            self.drop_all(t, dropped, log);
        }
    }

    pub(super) fn drop_all(
        &mut self,
        t: i64,
        verdicts: Vec<crate::ext::Verdict>,
        log: &mut Logger,
    ) {
        for d in verdicts {
            if let crate::ext::Verdict::Dropped(e, why) = d {
                self.dropped(t, &e, why, log);
            }
        }
    }
}

/// r18: 作業の結果の知らせ（`inbox`）の設定。
pub struct InboxCfg {
    pub inbox: crate::inbox::Inbox,
    /// 置き場を見る間隔（ms）。1 回に 1 件まで話す
    pub every_ms: u64,
    /// r20: 話すかどうかの状態（静かにする時間・集中中・黙らせる・夜の分のまとめ待ち）
    pub gate: crate::notice::NoticeGate,
    /// r20: 時計（地域の時差。確かめ用に始めの時刻と速さを替えられる）
    pub clock: crate::notice::Clock,
    /// 話しかけに答え終えてから、知らせを始めるまでに空ける時間（ms）
    pub after_talk_ms: u64,
}

#[derive(Debug, Clone)]
pub struct RunResult {
    pub label: String,
    pub heard: Option<String>,
    pub reply: String,
    pub breakdown: Option<Breakdown>,
    pub voice_ms: u64,
    pub voice_done_after_ms: Option<u64>,
    pub underruns: usize,
    pub chunks: usize,
    pub recognize_worker_ms: Option<u128>,
    /// r12: 返事を考えた時間（ms）と、LLM の返事か（false なら固定の返事に戻した）
    pub think_ms: Option<u128>,
    pub from_llm: bool,
    /// r13: 生の返事のまざり・話した文に残ったまざり（`llm::mix_kind`）
    pub mix: Option<&'static str>,
    pub spoken_mix: Option<&'static str>,
}
