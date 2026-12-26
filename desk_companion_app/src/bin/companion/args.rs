//! `companion` の引数。既定の値はここにまとめる（r49 で main から分けた。名前・既定・意味は変えていない）。
use std::path::PathBuf;
use std::time::Duration;

use desk_companion_app::ext::{DarkPolicy, Policy, QuietSpan};
use desk_companion_app::glitch::DEFAULT_TAIL_FADE_MS;
use desk_companion_app::inbox::Quiet;
use desk_companion_app::irodori::RefMode;
use desk_companion_app::listen::EndpointConfig;
use desk_companion_app::llm::{AvoidShort, ReplyStyle};
use desk_companion_app::notice::{parse_sim_keys, GateKey, SimAt};
use desk_companion_app::run::{HOLD_ADAPTIVE_MAX_MS, HOLD_MARGIN_MS};
use desk_companion_app::trivial::{Acoustic, Mode, DEFAULT_MODE};
use desk_companion_app::voice::IrodoriOptions;

use crate::{usage, IRODORI_CAPTION};

/// 返事を考える部分の引数。
pub struct LlmOpt {
    pub http: Option<String>,
    pub model: Option<String>,
    pub timeout: Duration,
    pub style: ReplyStyle,
    pub warm: bool,
    /// 固定の返事にする（--no-llm）
    pub no_llm: bool,
    /// r65: 中国語の言葉のトークンを `logit_bias` で禁じる（既定オン。`--no-zh-ban` で外す）
    pub zh_ban: bool,
    /// r100: 頼むスロット（`--llm-slot N`。無ければ llama-server が選ぶ）
    pub slot: Option<u32>,
    /// r105: イベントの言い方と温めの頼みのスロット（`--llm-ext-slot N`）
    pub ext_slot: Option<u32>,
    /// r161: 聞き取った文を LLM で直す（`--asr-fix`、既定オフ）・待つ上限（`--asr-fix-ms N`、既定 350）・
    /// スロット（`--asr-fix-slot N`。無ければ `--llm-ext-slot`。会話の `--llm-slot` と同じなら使い方の誤り）
    pub asr_fix: bool,
    pub asr_fix_ms: u64,
    pub asr_fix_slot: Option<u32>,
}

impl Default for LlmOpt {
    fn default() -> Self {
        Self {
            http: None,
            model: None,
            timeout: Duration::from_secs(15),
            style: ReplyStyle::default(),
            warm: true,
            no_llm: false,
            zh_ban: true,
            slot: None,
            ext_slot: None,
            asr_fix: false,
            asr_fix_ms: desk_companion_app::asr_fix::DEFAULT_MS,
            asr_fix_slot: None,
        }
    }
}

/// r162 の追い: `asr-eval` だけで、名前に寄せる言葉（`--haas-keywords`）の使い方を変えて測る（live は見ない）
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AsrKeywords {
    /// `--asr-keywords-all`: 聞き直しでなく、どの文も最初から寄せて聞く（「来るなら」→「来ルナら」になりうる。測る用）
    pub all: bool,
    /// `--asr-keywords-alpha X`: 寄せる強さ（既定は live と同じ 1.0）
    pub alpha: Option<f32>,
    /// `--asr-no-keywords`: 寄せない（聞き直しもしない。比べる用）
    pub off: bool,
}

/// `companion <cmd>` の後ろの引数（cmd ごとに使うものだけ読む）。
pub struct Args {
    pub runs: usize,
    pub text: String,
    pub texts: Option<Vec<String>>,
    pub fake: bool,
    pub warm: bool,
    pub haas: Option<(PathBuf, PathBuf)>,
    /// 聞き取りの装置（`auto` / `gpu` / `cpu`。無しなら libspeech の既定 auto）。
    pub haas_device: Option<String>,
    pub scripted: Option<String>,
    pub log_path: Option<PathBuf>,
    /// r71: mic-check で窓ごとの強さ（dB の数だけ）を書く先
    pub trace_levels: Option<PathBuf>,
    pub window: Option<PathBuf>,
    pub idle: Option<PathBuf>,
    pub core: Option<PathBuf>,
    /// 窓の大きさ（--size WxH）
    pub w: usize,
    pub h: usize,
    pub upper: f32,
    pub window_fps: u32,
    pub window_idle_fps: u32,
    pub window_threads: usize,
    pub window_idle_threads: usize,
    pub ambient: bool,
    /// r53: 口の開きを声の強さの 3 段で決める（既定オフ）
    pub mouth_voice_level: bool,
    pub irodori: Option<String>,
    pub caption: String,
    pub fallback: bool,
    pub iopts: IrodoriOptions,
    pub llm_opt: LlmOpt,
    pub ep_cfg: EndpointConfig,
    pub turns: Option<usize>,
    pub seconds: u64,
    pub mic_wavs: Vec<PathBuf>,
    // r18: 作業の結果の知らせ
    pub inbox_dir: Option<PathBuf>,
    pub inbox_state: Option<PathBuf>,
    pub inbox_every: u64,
    pub inbox_after_talk: u64,
    pub quiet: Option<Quiet>,
    // r19: 呼びかけ
    pub wake_on: bool,
    pub wake_phrases: Option<String>,
    pub wake_config: Option<PathBuf>,
    pub wake_fuzzy: bool,
    /// r74: `--wake-sound`（音の近さで当てる。既定オフ）
    pub wake_sound: bool,
    /// r90: 短い文が呼びかけでなかったら、この言葉に寄せて聞き直す（`--haas-keywords 言葉`。既定オフ）
    pub haas_keywords: Option<String>,
    /// r90: 捨てた文も記録に書く（`--wake-log-text`。既定オフ）
    pub wake_log_text: bool,
    /// r99: 文の終わりの呼びかけ（「〜、ルナ」）も受け付ける（`--wake-tail`。既定オフ）
    pub wake_tail: bool,
    /// r99: 窓の中の切れ端に返事をせず、次の話につなぐ（`--hold-fragments`。既定オフ）
    pub hold_fragments: bool,
    /// r100: 返事の頼みに添える前のやり取りの組の数（`--llm-history N`。既定 0 で添えない）
    pub llm_history: usize,
    /// r92: 窓の出し方
    pub look: desk_companion_app::run::WindowLook,
    /// r96: 窓の絵をブラウザに流す（`--web-view ADDR:PORT`・`--web-view-fps N`・`--web-view-token FILE`）
    pub web_view: Option<desk_companion_app::run::WebCfg>,
    /// r150: 窓の背景（`--background-dir`・`--background-hours`・`--background-fade-ms`。既定オフ）
    pub background_dir: Option<PathBuf>,
    pub background_hours: desk_companion_app::backdrop::DayBands,
    pub background_fade_ms: u64,
    /// オンデマンド部屋カメラの Unix ソケット（`--room-cam PATH`、既定オフ）
    pub room_cam: Option<PathBuf>,
    /// ゆるい定期見守り（`--room-watch`、既定オフ）と間隔分（`--room-watch-min N`、既定 30）
    pub room_watch: bool,
    pub room_watch_min: u64,
    /// r97: おやすみモード（`--story` と `--story-…`）
    pub story: Option<desk_companion_app::story::StoryCfg>,
    pub wake_window: Option<f64>,
    /// r76: `--wake-follow 秒`（会話の続きの窓。既定は wake.rs の 8 秒、0 で開けない）
    pub wake_follow: Option<f64>,
    pub sim_button: Vec<usize>,
    pub mute_minutes: Option<u32>,
    pub mic_gap: u64,
    pub warm_start_n: u32,
    pub tail_fade_ms: u32, // r25: 既定 50 ms。--tail-fade 0 で下げない
    pub hold_margin_ms: u64,
    pub hold_max_ms: u64,
    pub hold_adaptive: bool, // r22: 既定は切る（--hold-adaptive で入れる）
    pub hold_first_ms: u64,  // r21: 既定は待たない（応答が遅くなるため。--hold-first で入れる）
    // r116: 外のイベントの一言は区切りを全部作り終えてから鳴らす（既定オン。--no-ext-voice-gather で今までどおり）
    pub ext_voice_gather: bool,
    // r133: 話しかけを N 回終えるごとに区間の遅れ（p50・p95）を 1 行出す（既定 0 = 出さない。終わりのまとめには必ず出す）
    pub latency_every: u64,
    // r136: 出口のバッファの大きさ（フレーム）を頼む実験（既定 None = 今までどおり機器の既定）
    pub out_buffer_frames: Option<u32>,
    // r167: 起動時に音の出口を開く（既定オフ。一部のスピーカーは開いたときに機械音を出す）
    pub startup_test_tone: bool,
    /// r180: 音の出口の機器を開かない（確かめ用。声は実際の時間の速さで捨てる）
    pub audio_null: bool,
    // r141: 次の文の声がまだのとき、今の文の終わりを延ばして間を薄くする（既定オフ。--gap-stretch）と、その速さ（既定 0.9）
    pub gap_stretch: bool,
    pub gap_stretch_ratio: f32,
    // r163: 台本の読み上げ・おやすみモードの文の切れ目のつなぎ（既定オフ。--tts-join）
    pub tts_join: bool,
    pub sim_clock: Option<(u32, u32, u32)>,
    pub sim_speed: u32,
    pub sim_keys: Vec<(GateKey, SimAt)>,
    pub show_text: bool,
    // r162: `asr-eval` の置き場の根（--out）・自由に話す形（--freeform）・採点だけ（--score-only DIR）
    pub asr_out: Option<PathBuf>,
    pub asr_freeform: bool,
    pub asr_score_only: Option<PathBuf>,
    // r162 の追い: asr-eval だけの測る用の聞き直しの形（live・run-all は見ない。既定は live と同じ）
    pub asr_kw: AsrKeywords,
    /// 採点の結果を書く置き場（既定は録った置き場の score.txt / score.jsonl）
    pub asr_score_out: Option<PathBuf>,
    /// r162 の追い 3: 別に動かした聞き取りの文（JSONL `{id, hyp, ms}`）で採点する（--score-from-jsonl。聞き取りはしない）
    pub asr_score_hyps: Option<PathBuf>,
    // r164: asr-eval だけ。録る台本を別のファイル（1 行 1 文）にする。既定は無し（内蔵の 50 文）
    pub asr_prompts: Option<PathBuf>,
    pub log_text: bool,
    pub llm_stream: bool,
    // r36: 外からのイベントの入口（既定オフ）と、話す決まり
    pub ext_events: Option<PathBuf>,
    /// discord-bridge と音を行き来するソケット（既定オフ。通話の間はマイクとスピーカーの代わりに使う）
    pub discord_audio: Option<PathBuf>,
    pub ext_policy: Policy,
    pub ext_log: Option<PathBuf>,
    // r117: 夜間の無音の間のメールの知らせを取っておき、朝の一言に足す（既定オフ）。朝の一言を待つ分（既定 120）
    pub ext_night_mail_hold: bool,
    pub ext_night_mail_wait_min: i64,
    // r45: 短すぎる聞き取りでターンを起こさない（既定オフ）
    pub drop_trivial: bool,
    pub trivial_mode: Mode,
    // r46: 声の長さ・強さとの併用（既定オフ。--drop-trivial-utterance があるときだけ効く）
    pub trivial_acoustic: bool,
    pub acoustic: Acoustic,
    // r54: 割り込み（既定オフ）
    pub barge_in: bool,
    /// r77: 話し終えを早く当てる（`--early-end`、既定オフ）。下見するまでの黙り・途中らしいときの黙り（ms）
    pub early_end: bool,
    pub early_ms: u64,
    pub hang_incomplete: u64,
    /// r118: 長い話しかけ（`--listen-long-ms N`、既定 0 でオフ）。15 秒の区切りをつないで N ms まで 1 つのターンとして聞く
    pub listen_long_ms: u64,
    /// r77: つなぎの言葉（`--filler`、既定オフ）と、遅れのときに入れるまで（聞き取りから ms）
    pub filler: bool,
    pub filler_delay_ms: u64,
    /// r78: 先回りの返事（`--early-reply`、既定オフ。`--early-end` も付ける）
    pub early_reply: bool,
    /// r79: 割り込みと相づちの聞き分け（`--barge-backchannel`、既定オフ）
    pub barge_bc: bool,
    pub barge_decide_ms: u64,
    /// r135（r80 を置き換え）: 聞いている間のあいづち（既定オン。`--no-backchannel` で止める。`--listen-backchannel` は
    /// 前からの書き方として受け付け、何も変えない。r138 から非推奨で、使うと記録に 1 行）と頻度の段（`--backchannel-level low|mid|high`、既定 low）
    pub listen_bc: bool,
    pub bc_level: desk_companion_app::run::BcLevel,
    /// r81: 裏に任せる調べもの（`--delegate-search CMD`。既定オフ。例 scripts/web-search.sh）
    pub delegate_search: Option<PathBuf>,
    pub delegate_auto: bool,
    /// r84: 今日の日付・場所を添える（既定は日付だけ添える。`--place`・`--context-config F`・`--no-context`）
    pub place: Option<String>,
    pub context_config: Option<PathBuf>,
    pub context_on: bool,
    /// r85: 天気予報（`--weather CMD`、既定オフ。例 scripts/weather-jma.sh。場所は r84 の場所）
    pub weather: Option<PathBuf>,
    /// r103: 今日の予定のファイル（`--morning-agenda FILE`、既定なし。cal-bridge の agenda が書く）
    pub morning_agenda: Option<PathBuf>,
    /// r105: 待っている間、S 秒ごとに重みを温める頼みを送る（0 で送らない。`--llm-keep-warm S`）
    pub llm_keep_warm_s: u64,
    /// r88: `companion llm-eval` の問いの束・結果・頼みの間
    pub eval_items: Option<PathBuf>,
    pub eval_out: Option<PathBuf>,
    pub eval_gap_ms: u64,
    /// r88: 指示の例の渡し方（`--llm-examples turns|inline|off`。既定 turns = 今までどおり会話の組で渡す）
    pub llm_examples: Option<String>,
    pub barge: desk_companion_app::barge::BargeIn,
    // r48: 記憶（既定オフ）
    pub memory_dir: Option<PathBuf>,
    pub memory_daily: bool,
    pub memory_rollup: bool,
    /// r58: 思い出す仕組み（既定オフ）
    pub memory_recall: bool,
    /// r59: 声の「今のは忘れて」（既定オフ）
    pub memory_forget_voice: bool,
    pub memory_diary_voice: bool,
    /// 会話がうまくいったかの印（`--memory-reflect`、既定オフ）
    pub memory_reflect: bool,
    pub memory_mood: bool,
    /// r102: dreaming の保管庫（`--memory-dream VAULT`）
    pub memory_dream: Option<PathBuf>,
    /// task-runner の調べものメモの置き場（`--memory-notes DIR`、既定オフ）
    pub memory_notes: Option<PathBuf>,
    /// 読み直しの終わりに印象（雰囲気と話題の目次）も書く（`--memory-impression`、既定オフ）
    pub memory_impression: bool,
    pub memory_today: Option<String>,
    pub memory_max: Option<usize>,
    /// 記憶のガード（`--memory-guard`、既定オフ）
    pub memory_guard: bool,
    /// 記憶の版の層（`--memory-keep-versions`、既定オフ。整理の書き込みを版つきの一括置き換えにする）
    pub memory_keep_versions: bool,
    pub memory_avoid: Vec<QuietSpan>,
    pub memory_avoid_margin_min: u32,
    pub memory_busy_file: Option<PathBuf>,
    pub memory_busy_stale_min: u32,
    // r55: 決めた時刻のラジオの一言（既定オフ）。時刻は地域の 0 時からの分（--radio-briefing があるときだけ使う）
    pub radio_briefing: bool,
    /// 音楽（`--music`、既定オフ）。「〜かけて」で YouTube Music の検索を開く
    pub music: bool,
    pub touch: bool,
    pub heard_doubt: bool,
    /// `--tone LEVEL`（gentle・normal・spicy。既定 None で指示のまま）と `--tone-state FILE`（声で替えた強さを残す）
    pub tone: Option<desk_companion_app::tone::Level>,
    pub tone_state: Option<PathBuf>,
    pub radio_at_min: u32,
    // r121: 話した日を残すファイル（既定は main で $DC_TRIAL/radio-state.txt。`--radio-state off` で残さない）
    pub radio_state: Option<PathBuf>,
    pub radio_state_off: bool,
    // r155: 夜のふりかえりの一言（既定オフ）。時刻は地域の 0 時からの分（既定 21:30）
    pub evening_recap: bool,
    pub evening_recap_at_min: u32,
    pub evening_recap_state: Option<PathBuf>,
    pub evening_recap_state_off: bool,
    // r166: 夜間に Irodori と shiori-bert を入れ替えて話題を区切る（既定オフ）
    pub shiori_night: bool,
    pub shiori_model: Option<PathBuf>,
    pub shiori_unidic: Option<PathBuf>,
    pub shiori_margin_min: u32,
    pub shiori_timeout_min: u32,
    pub shiori_start_delay_min: u32,
    pub shiori_min_free_pct: u32,
    pub shiori_min_free_mb: u64,
    pub shiori_window: Option<desk_companion_app::ext::QuietSpan>,
    // r107: ポモドーロ（既定オン、`--no-pomodoro` で外す。使えるだけで、タイマーは声か F で始めるまで動かない）。
    // 長さ・回数・状態ファイルは --pomodoro なしでも効く。状態ファイルの既定は main で
    // $DC_TRIAL/pomodoro-state.tsv（`--pomodoro-state off` で書かない）
    pub pomodoro: bool,
    pub pomodoro_cfg: desk_companion_app::pomodoro::PomodoroCfg,
    pub pomodoro_state_off: bool,
    // r144: 声のタイマー（既定オン、`--no-voice-timer` で外す）。状態ファイルの既定は main で
    // $DC_TRIAL/voice-timer.tsv（`--voice-timer-state off` で書かない）
    pub voice_timer: bool,
    pub voice_timer_state: Option<PathBuf>,
    pub voice_timer_state_off: bool,
    // 夜のお薬の飲み忘れ防止（既定オフ）。記録の既定は main で $DC_TRIAL/medicine.tsv（`--medicine-state off` で書かない）
    pub medicine: bool,
    pub medicine_at: Option<u32>,
    pub medicine_state: Option<PathBuf>,
    pub medicine_state_off: bool,
    pub medicine_report_dir: Option<PathBuf>,
    // 声で決める時刻の差し替え（お薬・ラジオの一言の明日の分。既定オン、`--no-voice-schedule` で外す）。
    // 置き場の既定は main で $DC_TRIAL/schedule.tsv（`--voice-schedule-state off` で書かない）
    pub voice_schedule: bool,
    pub voice_schedule_state: Option<PathBuf>,
    pub voice_schedule_state_off: bool,
    // r109: Grok Bot のまとめ（既定オフ）。置き場の既定は main で $DC_TRIAL/grokbot-inbox、
    // 状態ファイルの既定は $DC_TRIAL/grokbot-state.tsv（`--grokbot-state off` で書かない）
    pub grokbot_digest: bool,
    // r110: 話しかけで予定・メールを聞かれたら、今日の予定と今日届いたメールの知らせの数を添える（既定オフ）
    pub ask_mailcal: bool,
    pub grokbot_dir: Option<PathBuf>,
    pub grokbot_state: Option<PathBuf>,
    pub grokbot_state_off: bool,
    /// r156: 眠い時間帯（`--sleepy-hours HH:MM-HH:MM`。既定 None でオフ）
    pub sleepy_hours: Option<desk_companion_app::mood::SleepyHours>,
    /// r158: Claude / Gemini への作業の頼み（`--task-ask`、既定オフ）・札の置き場（`--task-queue DIR`、オンのとき要る）・
    /// 聞き返しの答えを待つ秒（`--task-confirm-s`、既定 60）。`delegate_search`（r81 の調べもの）とは別
    pub task_ask: bool,
    pub task_redact: bool,
    pub task_queue: Option<PathBuf>,
    pub task_confirm_s: u64,
    /// r159: iPad の頁で選んだ台本をその場で読む（`--script-read`、既定オフ。`--web-view` と合言葉のファイルが要る）・
    /// 置き場（`--script-dir DIR`。既定は `--story-dir`、無ければ `$DC_TRIAL/stories`）。`--story`（おやすみモード）とは別
    pub script_read: bool,
    pub script_dir: Option<PathBuf>,
    /// r132: マイクの流れが止まったら既定の入力を開き直す（既定オン。`--no-mic-reopen` で外す）
    pub mic_reopen: bool,
    /// r138: 起動の記録に出す行（設定ファイルを読んだ・知らない名前・非推奨の引数）。値の中身は入れない
    pub notes: Vec<String>,
}

impl LlmOpt {
    /// r161: `--asr-fix` の頼むスロット（`--asr-fix-slot`、無ければ `--llm-ext-slot`）。会話のスロットと同じなら誤り
    /// （会話の頭の使い回しが崩れ、返事が遅れる）
    pub fn asr_fix_slot(&self) -> Result<Option<u32>, &'static str> {
        let s = self.asr_fix_slot.or(self.ext_slot);
        match (s, self.slot) {
            (Some(a), Some(b)) if a == b => Err("--asr-fix のスロットが会話の --llm-slot と同じ。--asr-fix-slot N（または --llm-ext-slot）で別のスロットにする"),
            _ => Ok(s),
        }
    }
}

/// r159: `--script-read` の頁の決まり。iPad の `/stories` 頁で選ぶので `--web-view` が要り、合言葉は本物のファイル
/// （`--web-view-token off` では断る）。使えなければ理由
pub fn script_read_web_err(web: Option<&desk_companion_app::run::WebCfg>) -> Option<&'static str> {
    let Some(w) = web.filter(|w| !w.addr.is_empty()) else {
        return Some("--script-read には --web-view ADDR:PORT が要る（iPad の /stories 頁で選ぶ）");
    };
    w.token_file
        .as_ref()
        .is_some_and(|t| t.as_os_str() == "off")
        .then_some("--script-read は --web-view-token off では使えない。合言葉のファイルを使う（--web-view-token FILE、既定 $DC_TRIAL/web-view-token）")
}

impl Default for Args {
    fn default() -> Self {
        Self {
            runs: 3usize,
            text: "こんにちは。今日もいっしょにがんばりましょう。".to_string(),
            texts: None,
            fake: false,
            warm: true,
            haas: None,
            haas_device: None,
            scripted: None,
            log_path: None,
            trace_levels: None,
            window: None,
            idle: None,
            core: None,
            w: 400,
            h: 500,
            upper: 0.3f32,
            window_fps: desk_companion_app::run::DEFAULT_WINDOW_FPS,
            window_idle_fps: desk_companion_app::run::DEFAULT_WINDOW_IDLE_FPS,
            window_threads: desk_companion_app::run::DEFAULT_WINDOW_THREADS,
            window_idle_threads: desk_companion_app::run::DEFAULT_WINDOW_IDLE_THREADS,
            ambient: true,
            mouth_voice_level: false,
            irodori: None,
            caption: IRODORI_CAPTION.to_string(),
            fallback: true,
            iopts: IrodoriOptions::default(),
            llm_opt: LlmOpt::default(),
            ep_cfg: EndpointConfig::default(),
            turns: None,
            seconds: 8u64,
            mic_wavs: Vec::new(),
            // r18: 作業の結果の知らせ
            inbox_dir: None,
            inbox_state: None,
            inbox_every: 30u64,
            inbox_after_talk: 20u64,
            quiet: Quiet::parse("23-7"),
            // r19: 呼びかけ
            wake_on: true,
            wake_phrases: None,
            wake_config: None,
            wake_fuzzy: false,
            wake_sound: false,
            haas_keywords: None,
            wake_log_text: false,
            wake_tail: false,
            hold_fragments: false,
            llm_history: 0,
            look: Default::default(),
            web_view: None,
            background_dir: None,
            background_hours: desk_companion_app::backdrop::DayBands::default(),
            background_fade_ms: desk_companion_app::backdrop::DEFAULT_FADE_MS,
            room_cam: None,
            room_watch: false,
            room_watch_min: desk_companion_app::vision::WATCH_DEFAULT_MIN,
            story: None,
            wake_window: None,
            wake_follow: None,
            sim_button: Vec::new(),
            mute_minutes: None,
            mic_gap: 2_500u64,
            warm_start_n: 0u32,
            tail_fade_ms: DEFAULT_TAIL_FADE_MS,
            hold_margin_ms: HOLD_MARGIN_MS,
            hold_max_ms: HOLD_ADAPTIVE_MAX_MS,
            hold_adaptive: false,
            hold_first_ms: 0u64,
            ext_voice_gather: true,
            latency_every: 0,
            out_buffer_frames: None,
            startup_test_tone: false,
            audio_null: false,
            gap_stretch: false,
            gap_stretch_ratio: desk_companion_app::gap_stretch::DEFAULT_RATIO,
            tts_join: false,
            sim_clock: None,
            sim_speed: 1u32,
            sim_keys: Vec::new(),
            show_text: false,
            asr_out: None,
            asr_freeform: false,
            asr_score_only: None,
            asr_kw: AsrKeywords::default(),
            asr_score_out: None,
            asr_score_hyps: None,
            asr_prompts: None,
            log_text: false,
            llm_stream: false,
            // r36: 外からのイベントの入口（既定オフ）と、話す決まり
            ext_events: None,
            discord_audio: None,
            ext_policy: Policy::default(),
            ext_log: None,
            ext_night_mail_hold: false,
            ext_night_mail_wait_min: desk_companion_app::nightmail::DEFAULT_WAIT_MIN,
            // r45: 短すぎる聞き取りでターンを起こさない（既定オフ）
            drop_trivial: false,
            trivial_mode: DEFAULT_MODE,
            // r46: 声の長さ・強さとの併用（既定オフ。--drop-trivial-utterance があるときだけ効く）
            trivial_acoustic: false,
            acoustic: Acoustic::default(),
            // r54: 割り込み（既定オフ）
            barge_in: false,
            early_end: false,
            early_ms: desk_companion_app::turn_end::DEFAULT_EARLY_MS,
            hang_incomplete: desk_companion_app::turn_end::DEFAULT_HANG_INCOMPLETE_MS,
            listen_long_ms: 0,
            filler: false,
            early_reply: false,
            barge_bc: false,
            listen_bc: true,
            bc_level: desk_companion_app::run::BcLevel::Low,
            delegate_search: None,
            delegate_auto: false,
            place: None,
            context_config: None,
            context_on: true,
            weather: None,
            morning_agenda: None,
            llm_keep_warm_s: 0,
            eval_items: None,
            eval_out: None,
            eval_gap_ms: 600,
            llm_examples: None,
            barge_decide_ms: desk_companion_app::barge::DEFAULT_DECIDE_MS,
            filler_delay_ms: desk_companion_app::run::DEFAULT_FILLER_DELAY_MS,
            barge: desk_companion_app::barge::BargeIn::default(),
            // r48: 記憶（既定オフ）
            memory_dir: None,
            memory_daily: false,
            memory_rollup: false,
            memory_recall: false,
            memory_forget_voice: false,
            memory_diary_voice: false,
            memory_reflect: false,
            memory_mood: false,
            memory_dream: None,
            memory_notes: None,
            memory_impression: false,
            memory_today: None,
            memory_max: None,
            memory_guard: false,
            memory_keep_versions: false,
            memory_avoid: Vec::new(),
            memory_avoid_margin_min: desk_companion_app::memory::guard::DEFAULT_MARGIN_MIN,
            memory_busy_file: None,
            memory_busy_stale_min: desk_companion_app::memory::guard::DEFAULT_BUSY_STALE_MIN,
            // r55: ラジオの一言（既定オフ）
            radio_briefing: false,
            music: false,
            touch: false,
            heard_doubt: false,
            tone: None,
            tone_state: None,
            radio_at_min: desk_companion_app::radio::DEFAULT_AT_MIN,
            radio_state: None,
            sleepy_hours: None,
            task_ask: false,
            task_redact: false,
            task_queue: None,
            task_confirm_s: desk_companion_app::task_ask::CONFIRM_S_DEFAULT,
            script_read: false,
            script_dir: None,
            radio_state_off: false,
            // r155: 夜のふりかえり（既定オフ、21:30）
            evening_recap: false,
            evening_recap_at_min: desk_companion_app::evening::DEFAULT_AT_MIN,
            evening_recap_state: None,
            evening_recap_state_off: false,
            shiori_night: false,
            shiori_model: None,
            shiori_unidic: None,
            shiori_margin_min: desk_companion_app::shiori_night::DEFAULT_MARGIN_MIN,
            shiori_timeout_min: desk_companion_app::shiori_night::DEFAULT_TIMEOUT_MIN,
            shiori_start_delay_min: desk_companion_app::shiori_night::DEFAULT_START_DELAY_MIN,
            shiori_min_free_pct: desk_companion_app::shiori_night::DEFAULT_MIN_FREE_PCT,
            shiori_min_free_mb: desk_companion_app::shiori_night::DEFAULT_MIN_FREE_MB,
            shiori_window: None,
            // r107: ポモドーロ（既定オン。25 分・5 分・15 分・4 回。始めるのは声か F）
            pomodoro: true,
            pomodoro_cfg: Default::default(),
            pomodoro_state_off: false,
            // r144: 声のタイマー（既定オン）
            voice_timer: true,
            voice_timer_state: None,
            voice_timer_state_off: false,
            medicine: false,
            medicine_at: None,
            medicine_state: None,
            medicine_state_off: false,
            medicine_report_dir: None,
            voice_schedule: true,
            voice_schedule_state: None,
            voice_schedule_state_off: false,
            // r109: Grok Bot のまとめ（既定オフ）
            grokbot_digest: false,
            ask_mailcal: true,
            grokbot_dir: None,
            grokbot_state: None,
            grokbot_state_off: false,
            mic_reopen: true,
            notes: Vec::new(),
        }
    }
}

/// 引数の後ろに続く値（次の「--」まで）を集める。
fn values_until_flag(a: &[String], from: usize) -> (Vec<String>, usize) {
    let mut j = from;
    while j < a.len() && !a[j].starts_with("--") {
        j += 1;
    }
    (a[from..j].to_vec(), j)
}

/// `a` は `std::env::args()` のすべて（0 番がプログラム、1 番が cmd）。知らない引数・読めない値は使い方を出して終わる。
/// r138: `--config FILE` があれば先にファイルの分を引数の前に並べる（引数で書いた名前はファイルの分を使わない。`config.rs`）
pub fn parse(a: &[String]) -> Args {
    let (a, notes) = crate::config::expand(a).unwrap_or_else(|e| crate::config::fail(&e));
    let a = a.as_slice();
    let mut o = Args {
        notes,
        ..Args::default()
    };
    let mut i = 2;
    while i < a.len() {
        // r138: 受け付けるが何も変えない古い引数は、記録に 1 度だけ知らせる
        if let Some(m) = crate::config::deprecation(&a[i]) {
            if !o.notes.iter().any(|n| n == m) {
                o.notes.push(m.to_string());
            }
        }
        let v = a.get(i + 1).cloned().unwrap_or_default();
        let mut step = 2;
        let secs =
            |v: &str| std::time::Duration::from_secs_f32(v.parse().unwrap_or_else(|_| usage()));
        match a[i].as_str() {
            "--runs" => o.runs = v.parse().unwrap_or_else(|_| usage()),
            "--text" => o.text = v,
            "--texts" => {
                o.texts = Some(
                    v.split('|')
                        .map(|x| x.to_string())
                        .filter(|x| !x.is_empty())
                        .collect(),
                )
            }
            "--fake" => {
                o.fake = true;
                step = 1;
            }
            "--no-warm" => {
                o.warm = false;
                step = 1;
            }
            "--haas" => {
                let m = a.get(i + 2).cloned().unwrap_or_else(|| usage());
                o.haas = Some((PathBuf::from(v), PathBuf::from(m)));
                step = 3;
            }
            "--haas-device" => {
                let d = v.to_ascii_lowercase();
                if !matches!(d.as_str(), "auto" | "gpu" | "cpu") && !d.starts_with("mtl") {
                    usage()
                }
                o.haas_device = Some(d);
            }
            "--scripted" => o.scripted = Some(v),
            "--log" => o.log_path = Some(PathBuf::from(v)),
            "--trace-levels" => o.trace_levels = Some(PathBuf::from(v)),
            "--window" => o.window = Some(PathBuf::from(v)),
            "--idle" => o.idle = Some(PathBuf::from(v)),
            "--core" => o.core = Some(PathBuf::from(v)),
            "--size" => {
                let (x, y) = v.split_once('x').unwrap_or_else(|| usage());
                o.w = x.parse().unwrap_or_else(|_| usage());
                o.h = y.parse().unwrap_or_else(|_| usage());
            }
            "--upper" => o.upper = v.parse().unwrap_or_else(|_| usage()),
            "--no-ambient" => {
                o.ambient = false;
                step = 1;
            }
            "--mouth-voice-level" => {
                o.mouth_voice_level = true;
                step = 1;
            }
            "--irodori" => o.irodori = Some(v),
            "--caption" => o.caption = v,
            "--no-fallback" => {
                o.fallback = false;
                step = 1;
            }
            "--no-ref" => {
                o.iopts.ref_mode = RefMode::None;
                step = 1;
            }
            "--self-ref" => {
                o.iopts.ref_mode = RefMode::SelfRef;
                step = 1;
            }
            "--ref" => {
                let (files, j) = values_until_flag(a, i + 1);
                o.iopts.ref_files.extend(files);
                o.iopts.ref_mode = RefMode::Sample;
                step = j - i;
            }
            "--ref-dir" => {
                o.iopts.ref_dir = Some(v);
                o.iopts.ref_mode = RefMode::Sample;
            }
            "--no-fast-first" => {
                o.iopts.fast_first = false;
                step = 1;
            }
            "--duration-scale" => o.iopts.duration_scale = v.parse().unwrap_or_else(|_| usage()),
            "--short-pad" => o.iopts.short_pad_ms = v.parse().unwrap_or_else(|_| usage()),
            "--melt-pick" => o.iopts.melt_pick = v.parse().unwrap_or_else(|_| usage()),
            "--melt-punct" => {
                o.iopts.melt_punct = true;
                step = 1;
            }
            "--melt-retry" => {
                o.iopts.melt_retry = true;
                step = 1;
            }
            "--no-melt-retry" => {
                o.iopts.melt_retry = false;
                step = 1;
            }
            "--irodori-model" => o.iopts.model = Some(v),
            "--log-text" => {
                o.log_text = true;
                step = 1;
            }
            "--first-split-min" => {
                o.iopts.first_split_min = Some(v.parse().unwrap_or_else(|_| usage()))
            }
            "--first-steps" => o.iopts.first_steps = Some(v.parse().unwrap_or_else(|_| usage())),
            "--split-min" => o.iopts.split_min_chars = v.parse().unwrap_or_else(|_| usage()),
            "--no-split-comma" => {
                o.iopts.split_comma = false;
                step = 1;
            }
            "--tail-clean" => {
                let m = v.trim().to_ascii_lowercase();
                if !matches!(m.as_str(), "off" | "wave" | "asr" | "asr-always") {
                    usage();
                }
                o.iopts.tail_clean = Some(m);
            }
            "--tail-retry" => {
                o.iopts.tail_retry = true;
                step = 1;
            }
            "--end-bang" => {
                o.iopts.end_bang = true;
                step = 1;
            }
            "--end-bang-on-cut" => {
                o.iopts.end_bang_on_cut = true;
                step = 1;
            }
            "--no-warm-ping" => {
                o.iopts.warm_ping = false;
                step = 1;
            }
            "--irodori-timeout" => o.iopts.request_timeout = secs(&v),
            "--max-restarts" => o.iopts.max_restarts = v.parse().unwrap_or_else(|_| usage()),
            "--wake" => o.wake_phrases = Some(v),
            "--wake-config" => o.wake_config = Some(PathBuf::from(v)),
            "--wake-window" => o.wake_window = Some(v.parse().unwrap_or_else(|_| usage())),
            "--wake-follow" => o.wake_follow = Some(v.parse().unwrap_or_else(|_| usage())),
            "--wake-fuzzy" => {
                o.wake_fuzzy = true;
                step = 1;
            }
            "--wake-sound" => {
                o.wake_sound = true;
                step = 1;
            }
            "--wake-log-text" => {
                o.wake_log_text = true;
                step = 1;
            }
            "--wake-tail" => {
                o.wake_tail = true;
                step = 1;
            }
            "--hold-fragments" => {
                o.hold_fragments = true;
                step = 1;
            }
            "--window-resizable" => {
                o.look.resizable = true;
                step = 1;
            }
            "--window-borderless" => {
                o.look.borderless = true;
                step = 1;
            }
            "--window-topmost" => {
                o.look.topmost = true;
                step = 1;
            }
            "--story" => {
                o.story.get_or_insert_with(Default::default);
                step = 1;
            }
            "--story-window" => {
                o.story.get_or_insert_with(Default::default).window =
                    desk_companion_app::story::parse_window(&v).unwrap_or_else(|| usage());
            }
            "--story-minutes" => {
                o.story.get_or_insert_with(Default::default).minutes =
                    v.parse().unwrap_or_else(|_| usage());
            }
            "--story-dark-s" => {
                o.story.get_or_insert_with(Default::default).dark_s =
                    v.parse().unwrap_or_else(|_| usage());
            }
            "--story-gap-ms" => {
                o.story.get_or_insert_with(Default::default).gap_ms =
                    v.parse().unwrap_or_else(|_| usage());
            }
            "--story-dir" => {
                o.story.get_or_insert_with(Default::default).dir = Some(PathBuf::from(v.clone()));
            }
            "--story-caption" => {
                o.story.get_or_insert_with(Default::default).caption =
                    Some(v.clone()).filter(|c| !c.is_empty() && c != "off");
            }
            "--story-prefix" => {
                o.story.get_or_insert_with(Default::default).prefix =
                    if v == "off" { String::new() } else { v.clone() };
            }
            "--story-prepare" => {
                o.story.get_or_insert_with(Default::default).prepare =
                    v.parse().unwrap_or_else(|_| usage());
            }
            "--story-prepare-dir" => {
                o.iopts.prepared_dir = Some(v.clone());
            }
            "--story-pick" => {
                o.iopts.asr_pick = v.parse().unwrap_or_else(|_| usage());
            }
            "--story-volume" => {
                o.story.get_or_insert_with(Default::default).volume =
                    v.parse().unwrap_or_else(|_| usage());
            }
            "--web-view" => {
                o.web_view
                    .get_or_insert_with(desk_companion_app::run::WebCfg::default)
                    .addr = v.clone();
            }
            "--web-view-fps" => {
                o.web_view
                    .get_or_insert_with(desk_companion_app::run::WebCfg::default)
                    .fps = v.parse().unwrap_or_else(|_| usage());
            }
            "--web-view-story-audio" => {
                o.web_view
                    .get_or_insert_with(desk_companion_app::run::WebCfg::default)
                    .story_audio = true;
                step = 1;
            }
            "--web-view-all-audio" => {
                o.web_view
                    .get_or_insert_with(desk_companion_app::run::WebCfg::default)
                    .all_audio = true;
                step = 1;
            }
            "--web-view-memory" => {
                o.web_view
                    .get_or_insert_with(desk_companion_app::run::WebCfg::default)
                    .memory = true;
                step = 1;
            }
            "--web-view-token" => {
                o.web_view
                    .get_or_insert_with(desk_companion_app::run::WebCfg::default)
                    .token_file = Some(PathBuf::from(v.clone()));
            }
            "--window-follow-extra" => {
                o.look.follow_extra = true;
                step = 1;
            }
            "--window-fps" => {
                o.window_fps =
                    desk_companion_app::run::parse_window_fps(&v).unwrap_or_else(|| usage());
            }
            "--window-idle-fps" => {
                o.window_idle_fps = desk_companion_app::run::parse_window_idle_fps(&v)
                    .unwrap_or_else(|| usage());
            }
            "--window-threads" => {
                o.window_threads = desk_companion_app::run::parse_window_threads(&v)
                    .unwrap_or_else(|| usage());
            }
            "--window-idle-threads" => {
                o.window_idle_threads = desk_companion_app::run::parse_window_threads(&v)
                    .unwrap_or_else(|| usage());
            }
            "--window-pos" => {
                let (x, y) = v.split_once(',').unwrap_or_else(|| usage());
                o.look.pos = Some((
                    x.trim().parse().unwrap_or_else(|_| usage()),
                    y.trim().parse().unwrap_or_else(|_| usage()),
                ));
            }
            "--background-dir" => {
                if v.is_empty() || v.starts_with("--") {
                    usage()
                }
                o.background_dir = Some(PathBuf::from(v));
            }
            "--background-hours" => {
                o.background_hours =
                    desk_companion_app::backdrop::DayBands::parse(&v).unwrap_or_else(|| usage());
            }
            "--background-fade-ms" => {
                o.background_fade_ms = v.parse().unwrap_or_else(|_| usage());
            }
            "--room-watch-min" => {
                o.room_watch_min = v.parse::<u64>().ok().filter(|&n| (5..=240).contains(&n)).unwrap_or_else(|| usage());
            }
            "--room-cam" => {
                o.room_cam = if v == "off" {
                    None
                } else {
                    Some(PathBuf::from(v))
                };
            }
            "--sleepy-hours" => {
                o.sleepy_hours = if v == "off" {
                    None
                } else {
                    Some(
                        desk_companion_app::mood::SleepyHours::parse(&v).unwrap_or_else(|| usage()),
                    )
                };
            }
            "--task-ask" => {
                o.task_ask = true;
                step = 1;
            }
            "--task-redact" => {
                o.task_redact = true;
                step = 1;
            }
            "--task-queue" => {
                if v.is_empty() || v.starts_with("--") {
                    usage()
                }
                o.task_queue = Some(PathBuf::from(v));
            }
            "--script-read" => {
                o.script_read = true;
                step = 1;
            }
            "--script-dir" => {
                if v.is_empty() || v.starts_with("--") {
                    usage()
                }
                o.script_dir = Some(PathBuf::from(v));
            }
            "--task-confirm-s" => {
                use desk_companion_app::task_ask::{CONFIRM_S_MAX, CONFIRM_S_MIN};
                o.task_confirm_s = v
                    .parse()
                    .ok()
                    .filter(|s| (CONFIRM_S_MIN..=CONFIRM_S_MAX).contains(s))
                    .unwrap_or_else(|| usage());
            }
            "--haas-keywords" => o.haas_keywords = Some(v).filter(|k| !k.trim().is_empty()),
            "--drop-trivial-utterance" => {
                o.drop_trivial = true;
                step = 1;
            }
            "--barge-in" => {
                o.barge_in = true;
                step = 1;
            }
            "--early-end" => {
                o.early_end = true;
                step = 1;
            }
            "--early-end-ms" => o.early_ms = v.parse().unwrap_or_else(|_| usage()),
            "--hang-incomplete" => o.hang_incomplete = v.parse().unwrap_or_else(|_| usage()),
            // r118: 0 でオフ。それ以外は 1 回の区切り（15 秒）より長く、60 秒まで
            "--listen-long-ms" => {
                o.listen_long_ms = v.parse().unwrap_or_else(|_| usage());
                let max = EndpointConfig::default().max_ms;
                if o.listen_long_ms != 0
                    && !(max + 1..=desk_companion_app::listen::LONG_MS_MAX)
                        .contains(&o.listen_long_ms)
                {
                    usage()
                }
            }
            "--filler" => {
                o.filler = true;
                step = 1;
            }
            "--early-reply" => {
                o.early_reply = true;
                step = 1;
            }
            "--barge-backchannel" => {
                o.barge_bc = true;
                step = 1;
            }
            "--delegate-search" => o.delegate_search = Some(PathBuf::from(v)),
            "--place" => o.place = Some(v),
            "--weather" => o.weather = Some(PathBuf::from(v)),
            "--morning-agenda" => o.morning_agenda = Some(PathBuf::from(v)),
            "--eval-items" => o.eval_items = Some(PathBuf::from(v)),
            "--eval-out" => o.eval_out = Some(PathBuf::from(v)),
            "--eval-gap-ms" => o.eval_gap_ms = v.parse().unwrap_or_else(|_| usage()),
            "--context-config" => o.context_config = Some(PathBuf::from(v)),
            "--no-context" => {
                o.context_on = false;
                step = 1;
            }
            // r135: 既定オンになった（前の書き方のまま動かしている常駐のために受け付ける）。r138: 非推奨（config::DEPRECATED）
            "--listen-backchannel" => {
                o.listen_bc = true;
                step = 1;
            }
            "--no-backchannel" => {
                o.listen_bc = false;
                step = 1;
            }
            "--backchannel-level" => {
                o.bc_level = desk_companion_app::run::BcLevel::parse(&v).unwrap_or_else(|| usage())
            }
            "--barge-decide-ms" => o.barge_decide_ms = v.parse().unwrap_or_else(|_| usage()),
            "--filler-delay-ms" => o.filler_delay_ms = v.parse().unwrap_or_else(|_| usage()),
            "--llm-history" => o.llm_history = v.parse().unwrap_or_else(|_| usage()),
            "--barge-in-guard-ms" => o.barge.guard_ms = v.parse().unwrap_or_else(|_| usage()),
            "--barge-in-db" => o.barge.min_db = v.parse().unwrap_or_else(|_| usage()),
            "--trivial-acoustic" => {
                o.trivial_acoustic = true;
                step = 1;
            }
            "--trivial-short-ms" => o.acoustic.short_ms = v.parse().unwrap_or_else(|_| usage()),
            "--trivial-quiet-db" => o.acoustic.quiet_db = v.parse().unwrap_or_else(|_| usage()),
            "--trivial-mode" => o.trivial_mode = Mode::parse(&v).unwrap_or_else(|| usage()),
            "--wake-off" => {
                o.wake_on = false;
                step = 1;
            }
            "--show-text" => {
                o.show_text = true;
                step = 1;
            }
            "--out" => o.asr_out = Some(PathBuf::from(v)).filter(|p| !p.as_os_str().is_empty()),
            "--freeform" => {
                o.asr_freeform = true;
                step = 1;
            }
            "--score-only" => {
                o.asr_score_only = Some(PathBuf::from(v)).filter(|p| !p.as_os_str().is_empty())
            }
            "--asr-keywords-all" => {
                o.asr_kw.all = true;
                step = 1;
            }
            "--asr-no-keywords" => {
                o.asr_kw.off = true;
                step = 1;
            }
            "--asr-keywords-alpha" => {
                o.asr_kw.alpha = Some(
                    v.parse()
                        .ok()
                        .filter(|a: &f32| *a > 0.0 && a.is_finite())
                        .unwrap_or_else(|| usage()),
                )
            }
            "--score-out" => {
                o.asr_score_out = Some(PathBuf::from(v)).filter(|p| !p.as_os_str().is_empty())
            }
            "--score-from-jsonl" => {
                o.asr_score_hyps = Some(PathBuf::from(v)).filter(|p| !p.as_os_str().is_empty())
            }
            "--prompts" => {
                o.asr_prompts = Some(PathBuf::from(v)).filter(|p| !p.as_os_str().is_empty())
            }
            "--sim-button" => {
                o.sim_button = v.split(',').filter_map(|x| x.trim().parse().ok()).collect()
            }
            "--tail-fade" => o.tail_fade_ms = v.parse().unwrap_or_else(|_| usage()),
            "--warm-start" => o.warm_start_n = v.parse().unwrap_or_else(|_| usage()),
            "--hold-margin" => o.hold_margin_ms = v.parse().unwrap_or_else(|_| usage()),
            "--hold-max" => o.hold_max_ms = v.parse().unwrap_or_else(|_| usage()),
            "--hold-adaptive" => {
                o.hold_adaptive = true;
                step = 1;
            }
            "--hold-first" => {
                o.hold_first_ms = 600;
                step = 1;
            }
            "--no-ext-voice-gather" => {
                o.ext_voice_gather = false;
                step = 1;
            }
            "--latency-every" => o.latency_every = v.parse().unwrap_or_else(|_| usage()),
            "--out-buffer-frames" => {
                o.out_buffer_frames = out_buffer_frames(&v).unwrap_or_else(|| usage())
            }
            "--startup-test-tone" => {
                o.startup_test_tone = true;
                step = 1;
            }
            "--audio-null" => {
                o.audio_null = true;
                step = 1;
            }
            "--gap-stretch" => {
                o.gap_stretch = true;
                step = 1;
            }
            "--tts-join" => {
                o.tts_join = true;
                step = 1;
            }
            "--gap-stretch-ratio" => {
                o.gap_stretch_ratio = v
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .and_then(desk_companion_app::gap_stretch::fit_ratio)
                    .unwrap_or_else(|| usage())
            }
            "--mic-gap" => o.mic_gap = v.parse().unwrap_or_else(|_| usage()),
            "--mute-minutes" => o.mute_minutes = Some(v.parse().unwrap_or_else(|_| usage())),
            "--sim-clock" => {
                let p: Vec<u32> = v.split(':').filter_map(|x| x.parse().ok()).collect();
                if !(2..=3).contains(&p.len()) || p[0] > 23 || p[1] > 59 {
                    usage()
                }
                o.sim_clock = Some((p[0], p[1], p.get(2).copied().unwrap_or(0).min(59)));
            }
            "--sim-speed" => o.sim_speed = v.parse().unwrap_or_else(|_| usage()),
            "--sim-keys" => o.sim_keys = parse_sim_keys(&v),
            "--ext-events" => o.ext_events = Some(PathBuf::from(v)),
            "--discord-audio" => o.discord_audio = Some(PathBuf::from(v)),
            "--ext-quiet" => {
                o.ext_policy.quiet = if v == "off" {
                    None
                } else {
                    Some(QuietSpan::parse(&v).unwrap_or_else(|| usage()))
                }
            }
            "--ext-max-per-hour" => {
                o.ext_policy.max_per_hour = v.parse().unwrap_or_else(|_| usage())
            }
            "--ext-queue-ttl" => o.ext_policy.queue_ttl_s = v.parse().unwrap_or_else(|_| usage()),
            "--ext-convo-hold" => o.ext_policy.convo_hold_s = v.parse().unwrap_or_else(|_| usage()),
            "--ext-quiet-exempt" => {
                o.ext_policy.quiet_exempt = v
                    .split(',')
                    .map(|k| k.trim().to_string())
                    .filter(|k| !k.is_empty())
                    .collect()
            }
            "--ext-dark-policy" => {
                o.ext_policy.dark = DarkPolicy::parse(&v).unwrap_or_else(|| usage())
            }
            "--ext-log" => o.ext_log = Some(PathBuf::from(v)),
            "--ext-night-mail-hold" => {
                o.ext_night_mail_hold = true;
                step = 1;
            }
            "--ext-night-mail-wait" => {
                o.ext_night_mail_wait_min = v
                    .parse()
                    .ok()
                    .filter(|m| (0..=720).contains(m))
                    .unwrap_or_else(|| usage())
            }
            "--inbox" => o.inbox_dir = Some(PathBuf::from(v)),
            "--inbox-state" => o.inbox_state = Some(PathBuf::from(v)),
            "--inbox-every" => o.inbox_every = v.parse().unwrap_or_else(|_| usage()),
            "--inbox-after-talk" => o.inbox_after_talk = v.parse().unwrap_or_else(|_| usage()),
            "--quiet" => {
                o.quiet = if v == "off" {
                    None
                } else {
                    Some(Quiet::parse(&v).unwrap_or_else(|| usage()))
                }
            }
            "--llm-http" => o.llm_opt.http = Some(v),
            "--llm-slot" => o.llm_opt.slot = Some(v.parse().unwrap_or_else(|_| usage())),
            "--llm-ext-slot" => o.llm_opt.ext_slot = Some(v.parse().unwrap_or_else(|_| usage())),
            "--asr-fix-ms" => {
                o.llm_opt.asr_fix_ms = v.parse().ok().filter(|n| *n > 0).unwrap_or_else(|| usage())
            }
            "--asr-fix-slot" => {
                o.llm_opt.asr_fix_slot = Some(v.parse().unwrap_or_else(|_| usage()))
            }
            "--llm-keep-warm" => o.llm_keep_warm_s = v.parse().unwrap_or_else(|_| usage()),
            "--llm-model" => o.llm_opt.model = Some(v),
            "--llm-timeout" => o.llm_opt.timeout = secs(&v),
            "--llm-max-chars" => o.llm_opt.style.max_chars = v.parse().unwrap_or_else(|_| usage()),
            "--llm-max-tokens" => {
                o.llm_opt.style.max_tokens = v.parse().unwrap_or_else(|_| usage())
            }
            "--llm-system" => o.llm_opt.style.system = v,
            "--llm-dump" => o.llm_opt.style.dump = Some(PathBuf::from(v)),
            "--llm-lora" => {
                o.llm_opt.style.lora = desk_companion_app::llm::parse_lora(&v).unwrap_or_else(|e| {
                    eprintln!("--llm-lora {v}: {e}");
                    std::process::exit(2)
                })
            }
            "--llm-examples-file" => {
                let t = std::fs::read_to_string(&v).unwrap_or_else(|e| {
                    eprintln!("--llm-examples-file {v}: {e}");
                    std::process::exit(2)
                });
                o.llm_opt.style.examples = desk_companion_app::llm::parse_examples(&t)
                    .unwrap_or_else(|e| {
                        eprintln!("--llm-examples-file {v}: {e}");
                        std::process::exit(2)
                    });
            }
            "--plan-critique" => {
                o.llm_opt.style.plan = match v.as_str() {
                    "off" => None,
                    "on" => Some(desk_companion_app::plan_critique::default_examples()),
                    f => {
                        let t = std::fs::read_to_string(f).unwrap_or_else(|e| {
                            eprintln!("--plan-critique {f}: {e}");
                            std::process::exit(2)
                        });
                        Some(desk_companion_app::llm::parse_examples(&t).unwrap_or_else(|e| {
                            eprintln!("--plan-critique {f}: {e}");
                            std::process::exit(2)
                        }))
                    }
                }
            }
            "--llm-lora-when" => match v.as_str() {
                "down" => o.llm_opt.style.lora_down = true,
                "always" => o.llm_opt.style.lora_down = false,
                _ => {
                    eprintln!("--llm-lora-when {v}: down か always");
                    std::process::exit(2);
                }
            },
            "--llm-examples" => match v.as_str() {
                "turns" | "inline" | "marked" | "off" => o.llm_examples = Some(v),
                _ => usage(),
            },
            "--avoid-short" => {
                let mut a = o.llm_opt.style.avoid_short.clone().unwrap_or(AvoidShort {
                    min_chars: 8,
                    ..Default::default()
                });
                for m in v.split(',') {
                    match m.trim() {
                        "prompt" => a.prompt = true,
                        "check" => a.check = true,
                        "grammar" => a.grammar = true,
                        _ => usage(),
                    }
                }
                o.llm_opt.style.avoid_short = Some(a);
            }
            "--avoid-short-min" => {
                let n: usize = v.parse().unwrap_or_else(|_| usage());
                let mut a = o.llm_opt.style.avoid_short.clone().unwrap_or_default();
                a.min_chars = n;
                o.llm_opt.style.avoid_short = Some(a);
            }
            "--llm-temperature" => {
                o.llm_opt.style.temperature = v.parse().unwrap_or_else(|_| usage())
            }
            "--memory-dir" => o.memory_dir = Some(PathBuf::from(v)),
            "--memory-daily" => {
                o.memory_daily = true;
                step = 1;
            }
            "--memory-rollup" => {
                o.memory_rollup = true;
                step = 1;
            }
            "--memory-recall" => {
                o.memory_recall = true;
                step = 1;
            }
            "--memory-forget-voice" => {
                o.memory_forget_voice = true;
                step = 1;
            }
            "--memory-diary-voice" => {
                o.memory_diary_voice = true;
                step = 1;
            }
            "--memory-reflect" => {
                o.memory_reflect = true;
                step = 1;
            }
            "--memory-mood" => {
                o.memory_mood = true;
                step = 1;
            }
            "--memory-dream" => o.memory_dream = Some(PathBuf::from(v)),
            "--memory-notes" => o.memory_notes = Some(PathBuf::from(v)),
            "--tone" => match desk_companion_app::tone::Level::parse_name(&v) {
                Some(l) => o.tone = Some(l),
                None => usage(),
            },
            "--tone-state" => o.tone_state = Some(PathBuf::from(v)),
            "--memory-impression" => {
                o.memory_impression = true;
                step = 1;
            }
            "--memory-today" => o.memory_today = Some(v),
            "--memory-max-chars" => o.memory_max = Some(v.parse().unwrap_or_else(|_| usage())),
            "--memory-guard" => {
                o.memory_guard = true;
                step = 1;
            }
            "--memory-keep-versions" => {
                o.memory_keep_versions = true;
                step = 1;
            }
            "--memory-avoid" => {
                let (vals, j) = values_until_flag(a, i + 1);
                if vals.is_empty() {
                    usage()
                }
                for x in vals {
                    o.memory_avoid
                        .push(QuietSpan::parse(&x).unwrap_or_else(|| usage()));
                }
                step = j - i;
            }
            "--memory-avoid-margin-min" => {
                o.memory_avoid_margin_min = v.parse().unwrap_or_else(|_| usage());
            }
            "--memory-busy-file" => {
                if v.is_empty() || v.starts_with("--") {
                    usage()
                }
                o.memory_busy_file = Some(PathBuf::from(v));
            }
            "--memory-busy-stale-min" => {
                o.memory_busy_stale_min = v.parse().unwrap_or_else(|_| usage());
            }
            "--radio-briefing" => {
                o.radio_briefing = true;
                step = 1;
            }
            "--room-watch" => {
                o.room_watch = true;
                step = 1;
            }
            "--music" => {
                o.music = true;
                step = 1;
            }
            "--touch" => {
                o.touch = true;
                step = 1;
            }
            "--heard-doubt" => {
                o.heard_doubt = true;
                step = 1;
            }
            "--delegate-auto" => {
                o.delegate_auto = true;
                step = 1;
            }
            "--radio-at" => {
                o.radio_at_min = desk_companion_app::radio::parse_at(&v).unwrap_or_else(|| usage())
            }
            "--radio-state" => {
                if v == "off" {
                    o.radio_state_off = true;
                    o.radio_state = None;
                } else if v.is_empty() || v.starts_with("--") {
                    usage()
                } else {
                    o.radio_state_off = false;
                    o.radio_state = Some(PathBuf::from(v.clone()));
                }
            }
            "--evening-recap" => {
                o.evening_recap = true;
                step = 1;
            }
            "--evening-recap-at" => {
                o.evening_recap_at_min =
                    desk_companion_app::radio::parse_at(&v).unwrap_or_else(|| usage())
            }
            "--evening-recap-state" => {
                if v == "off" {
                    o.evening_recap_state_off = true;
                    o.evening_recap_state = None;
                } else if v.is_empty() || v.starts_with("--") {
                    usage()
                } else {
                    o.evening_recap_state_off = false;
                    o.evening_recap_state = Some(PathBuf::from(v));
                }
            }
            "--shiori-night" => {
                o.shiori_night = true;
                step = 1;
            }
            "--shiori-model" => o.shiori_model = Some(PathBuf::from(v)),
            "--shiori-unidic" => o.shiori_unidic = Some(PathBuf::from(v)),
            "--shiori-margin-min" => {
                o.shiori_margin_min = v.parse().unwrap_or_else(|_| usage())
            }
            "--shiori-timeout-min" => {
                o.shiori_timeout_min = v.parse().unwrap_or_else(|_| usage())
            }
            "--shiori-start-delay-min" => {
                o.shiori_start_delay_min = v.parse().unwrap_or_else(|_| usage())
            }
            "--shiori-min-free-pct" => {
                o.shiori_min_free_pct = v.parse().unwrap_or_else(|_| usage())
            }
            "--shiori-min-free-mb" => {
                o.shiori_min_free_mb = v.parse().unwrap_or_else(|_| usage())
            }
            "--shiori-window" => {
                o.shiori_window = Some(
                    desk_companion_app::ext::QuietSpan::parse(&v).unwrap_or_else(|| usage()),
                )
            }
            "--pomodoro" => {
                o.pomodoro = true;
                step = 1;
            }
            "--mic-reopen" => {
                o.mic_reopen = true;
                step = 1;
            }
            "--no-mic-reopen" => {
                o.mic_reopen = false;
                step = 1;
            }
            "--no-pomodoro" => {
                o.pomodoro = false;
                step = 1;
            }
            "--voice-timer" => {
                o.voice_timer = true;
                step = 1;
            }
            "--no-voice-timer" => {
                o.voice_timer = false;
                step = 1;
            }
            "--voice-timer-state" => {
                if v == "off" {
                    o.voice_timer_state_off = true;
                    o.voice_timer_state = None;
                } else if v.is_empty() || v.starts_with("--") {
                    usage()
                } else {
                    o.voice_timer_state_off = false;
                    o.voice_timer_state = Some(PathBuf::from(v.clone()));
                }
            }
            "--medicine" => {
                o.medicine = true;
                step = 1;
            }
            "--medicine-at" => {
                o.medicine_at = Some(
                    desk_companion_app::medicine::parse_hhmm(&v).unwrap_or_else(|| usage()),
                )
            }
            "--medicine-state" => {
                if v == "off" {
                    o.medicine_state_off = true;
                    o.medicine_state = None;
                } else if v.is_empty() || v.starts_with("--") {
                    usage()
                } else {
                    o.medicine_state_off = false;
                    o.medicine_state = Some(PathBuf::from(v.clone()));
                }
            }
            "--medicine-report-dir" => {
                if v.is_empty() || v.starts_with("--") {
                    usage()
                }
                o.medicine_report_dir = Some(PathBuf::from(v.clone()));
            }
            "--no-voice-schedule" => {
                o.voice_schedule = false;
                step = 1;
            }
            "--voice-schedule-state" => {
                if v == "off" {
                    o.voice_schedule_state_off = true;
                    o.voice_schedule_state = None;
                } else if v.is_empty() || v.starts_with("--") {
                    usage()
                } else {
                    o.voice_schedule_state_off = false;
                    o.voice_schedule_state = Some(PathBuf::from(v.clone()));
                }
            }
            "--pomodoro-work" => {
                o.pomodoro_cfg.work_min =
                    desk_companion_app::pomodoro::parse_minutes(&v).unwrap_or_else(|| usage())
            }
            "--pomodoro-break" => {
                o.pomodoro_cfg.break_min =
                    desk_companion_app::pomodoro::parse_minutes(&v).unwrap_or_else(|| usage())
            }
            "--pomodoro-long-break" => {
                o.pomodoro_cfg.long_break_min =
                    desk_companion_app::pomodoro::parse_minutes(&v).unwrap_or_else(|| usage())
            }
            "--pomodoro-cycles" => {
                o.pomodoro_cfg.cycles =
                    desk_companion_app::pomodoro::parse_cycles(&v).unwrap_or_else(|| usage())
            }
            "--pomodoro-state" => {
                if v == "off" {
                    o.pomodoro_state_off = true;
                    o.pomodoro_cfg.state_file = None;
                } else if v.is_empty() || v.starts_with("--") {
                    usage()
                } else {
                    o.pomodoro_state_off = false;
                    o.pomodoro_cfg.state_file = Some(PathBuf::from(v.clone()));
                }
            }
            "--grokbot-digest" => {
                o.grokbot_digest = true;
                step = 1;
            }
            // r112 で既定オン。r138: 非推奨（config::DEPRECATED）
            "--ask-mailcal" => {
                o.ask_mailcal = true;
                step = 1;
            }
            // r112: 既定でオンにしたので、止めるとき用
            "--no-ask-mailcal" => {
                o.ask_mailcal = false;
                step = 1;
            }
            "--grokbot-dir" => {
                if v.is_empty() || v.starts_with("--") {
                    usage()
                }
                o.grokbot_dir = Some(PathBuf::from(v.clone()));
            }
            "--grokbot-state" => {
                if v == "off" {
                    o.grokbot_state_off = true;
                    o.grokbot_state = None;
                } else if v.is_empty() || v.starts_with("--") {
                    usage()
                } else {
                    o.grokbot_state_off = false;
                    o.grokbot_state = Some(PathBuf::from(v.clone()));
                }
            }
            "--no-llm" => {
                o.llm_opt.no_llm = true;
                step = 1;
            }
            "--asr-fix" => {
                o.llm_opt.asr_fix = true;
                step = 1;
            }
            "--llm-stream" => {
                o.llm_stream = true;
                step = 1;
            }
            "--no-llm-warm" => {
                o.llm_opt.warm = false;
                step = 1;
            }
            "--no-zh-ban" => {
                o.llm_opt.zh_ban = false;
                step = 1;
            }
            "--mic-wav" => {
                let (files, j) = values_until_flag(a, i + 1);
                o.mic_wavs.extend(files.into_iter().map(PathBuf::from));
                step = j - i;
            }
            "--turns" => o.turns = Some(v.parse().unwrap_or_else(|_| usage())),
            "--seconds" => o.seconds = v.parse().unwrap_or_else(|_| usage()),
            "--hang" => o.ep_cfg.hang_ms = v.parse().unwrap_or_else(|_| usage()),
            "--start-db" => o.ep_cfg.start_db = v.parse().unwrap_or_else(|_| usage()),
            "--preroll" => o.ep_cfg.preroll_ms = v.parse().unwrap_or_else(|_| usage()),
            _ => usage(),
        }
        i += step;
    }
    if o.llm_stream {
        // r26: 区切りは声の区切りと同じ決まり（Irodori は --split-min・--first-split-min、ほかの声は 4）
        let sm = if o.irodori.is_some() {
            o.iopts.split_min_chars.max(1)
        } else {
            4
        };
        let fm = if o.irodori.is_some() {
            o.iopts.first_split_min.unwrap_or(sm)
        } else {
            4
        };
        o.llm_opt.style.stream = Some((fm, sm));
    }
    // r88: 例を会話の組で渡すと、モデルが例を「前に話したこと」と取り違える（`eval/llm` の測り）。
    // inline は指示の文の後ろに「返事の例」として書き、会話の組からは外す
    match o.llm_examples.as_deref() {
        Some("inline") => {
            let st = &mut o.llm_opt.style;
            st.system = desk_companion_app::llm::inline_examples(&st.system, &st.examples);
            st.examples.clear();
        }
        Some("off") => o.llm_opt.style.examples.clear(),
        Some("marked") => {
            o.llm_opt.style.example_mark = Some(desk_companion_app::llm::EXAMPLE_MARK.into())
        }
        _ => {}
    }
    o.iopts.log_text = o.log_text;
    // r171: 返事の頼みを組むときに参照する（オフなら指示は今までと同じ）
    o.llm_opt.style.music = o.music;
    o.llm_opt.style.task_ask = o.task_ask;
    o.llm_opt.style.room_cam = o.room_cam.clone();
    // 毒の強さ: 返事を作る側と声の頼み（main の `Tone`）が同じ数を分け合う。置き場の強さは main で読む
    o.llm_opt.style.mood = o.memory_mood.then(|| std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0)));
    o.llm_opt.style.tone = o.tone.map(|l| std::sync::Arc::new(std::sync::atomic::AtomicU8::new(l as u8)));
    o
}

/// r136: `--out-buffer-frames` の値を読む。0 は付けないのと同じ（Some(None)）、32〜8192 はその値、
/// 数でない・1〜31・8192 を越える値は打ち間違いとみなして None（使い方を出して終わる）
pub fn out_buffer_frames(v: &str) -> Option<Option<u32>> {
    use desk_companion_app::audio_out::{OUT_BUFFER_MAX, OUT_BUFFER_MIN};
    match v.trim().parse::<u32>().ok()? {
        0 => Some(None),
        n if (OUT_BUFFER_MIN..=OUT_BUFFER_MAX).contains(&n) => Some(Some(n)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &[&str]) -> Args {
        let mut a = vec!["companion".to_string(), "live".to_string()];
        a.extend(s.iter().map(|x| x.to_string()));
        parse(&a)
    }

    #[test]
    fn voice_schedule_is_on_by_default_and_can_be_turned_off() {
        let o = p(&[]);
        assert!(o.voice_schedule && o.voice_schedule_state.is_none() && !o.voice_schedule_state_off);
        let o = p(&["--no-voice-schedule", "--voice-schedule-state", "off"]);
        assert!(!o.voice_schedule && o.voice_schedule_state_off);
        let o = p(&["--voice-schedule-state", "/tmp/s.tsv"]);
        assert_eq!(o.voice_schedule_state, Some(PathBuf::from("/tmp/s.tsv")));
    }

    /// r162: `asr-eval` の引数（既定はどれも無し）
    #[test]
    fn asr_eval_flags() {
        let o = p(&[]);
        assert!(o.asr_out.is_none() && !o.asr_freeform && o.asr_score_only.is_none());
        let o = p(&[
            "--out",
            "/tmp/a",
            "--freeform",
            "--score-only",
            "/tmp/b",
            "--turns",
            "1",
        ]);
        assert_eq!(o.asr_out, Some(PathBuf::from("/tmp/a")));
        assert!(o.asr_freeform);
        assert_eq!(o.asr_score_only, Some(PathBuf::from("/tmp/b")));
        assert_eq!(o.turns, Some(1));
        // r162 の追い: 測る用の聞き直しの形。既定はどれも無し（live と同じ聞き直し）
        let o = p(&[]);
        assert_eq!(o.asr_kw, AsrKeywords::default());
        assert!(!o.asr_kw.all && !o.asr_kw.off && o.asr_kw.alpha.is_none());
        assert!(o.asr_score_out.is_none());
        assert!(o.asr_score_hyps.is_none());
        assert!(o.asr_prompts.is_none(), "r164: 既定は内蔵の台本");
        assert_eq!(
            p(&["--prompts", "/tmp/p.txt"]).asr_prompts,
            Some(PathBuf::from("/tmp/p.txt"))
        );
        let o = p(&[
            "--asr-keywords-all",
            "--asr-keywords-alpha",
            "1.5",
            "--asr-no-keywords",
            "--score-out",
            "/tmp/c",
            "--score-from-jsonl",
            "/tmp/h.jsonl",
            "--turns",
            "1",
        ]);
        assert!(o.asr_kw.all && o.asr_kw.off);
        assert_eq!(o.asr_kw.alpha, Some(1.5));
        assert_eq!(o.asr_score_out, Some(PathBuf::from("/tmp/c")));
        assert_eq!(o.asr_score_hyps, Some(PathBuf::from("/tmp/h.jsonl")));
        assert_eq!(o.turns, Some(1), "スイッチは値を取らない");
    }

    #[test]
    fn defaults_are_unchanged() {
        let o = p(&[]);
        assert_eq!(o.runs, 3);
        assert!(o.warm && o.ambient && o.fallback && o.wake_on);
        assert!(!o.mouth_voice_level, "r53: 既定オフ");
        assert_eq!((o.w, o.h), (400, 500));
        assert_eq!(o.upper, 0.3);
        assert_eq!(o.tail_fade_ms, 50);
        assert_eq!(o.hold_first_ms, 0);
        assert!(!o.hold_adaptive);
        assert!(
            o.ext_voice_gather,
            "r116: 知らせの一言は既定で集めてから鳴らす"
        );
        let o = p(&["--no-ext-voice-gather", "--turns", "1"]);
        assert!(!o.ext_voice_gather);
        assert_eq!(o.turns, Some(1), "--no-ext-voice-gather は値を取らない");
        // r133: 区間の遅れの途中の 1 行は既定で出さない
        assert_eq!(p(&[]).latency_every, 0);
        let o = p(&["--latency-every", "20", "--turns", "2"]);
        assert_eq!((o.latency_every, o.turns), (20, Some(2)));
        // r136: 出口のバッファは既定で頼まない（機器の既定のまま）
        assert_eq!(p(&[]).out_buffer_frames, None);
        let o = p(&["--out-buffer-frames", "256", "--turns", "2"]);
        assert_eq!((o.out_buffer_frames, o.turns), (Some(256), Some(2)));
        assert_eq!(p(&["--out-buffer-frames", "0"]).out_buffer_frames, None);
        // r167: 起動時の出口の確かめは既定オフ
        assert!(!p(&[]).startup_test_tone);
        let o = p(&["--startup-test-tone", "--turns", "1"]);
        assert!(o.startup_test_tone);
        assert_eq!(o.turns, Some(1), "--startup-test-tone は値を取らない");
        assert!(!p(&[]).audio_null);
        let o = p(&["--audio-null", "--turns", "1"]);
        assert!(o.audio_null);
        assert_eq!(o.turns, Some(1), "--audio-null は値を取らない");
    }

    #[test]
    fn r163_tts_join_is_off_by_default() {
        assert!(!p(&[]).tts_join, "r163: 文の切れ目のつなぎは既定オフ");
        let o = p(&["--tts-join", "--turns", "2"]);
        assert!(o.tts_join);
        assert_eq!(o.turns, Some(2), "--tts-join は値を取らない");
        assert!(!o.gap_stretch, "--gap-stretch とは別");
    }

    #[test]
    fn r141_gap_stretch_flags() {
        use desk_companion_app::gap_stretch::active_ratio;
        // 既定オフ・0.9 倍
        let o = p(&[]);
        assert!(!o.gap_stretch);
        assert_eq!(o.gap_stretch_ratio, 0.9);
        assert_eq!(active_ratio(o.gap_stretch, o.gap_stretch_ratio), None);
        let o = p(&["--gap-stretch", "--turns", "2"]);
        assert!(o.gap_stretch);
        assert_eq!(o.turns, Some(2), "--gap-stretch は値を取らない");
        assert_eq!(active_ratio(o.gap_stretch, o.gap_stretch_ratio), Some(0.9));
        // 速さは 0.85〜1.0 に丸める
        let o = p(&["--gap-stretch", "--gap-stretch-ratio", "0.5"]);
        assert_eq!(o.gap_stretch_ratio, 0.85);
        let o = p(&["--gap-stretch-ratio", "0.95", "--gap-stretch"]);
        assert_eq!(o.gap_stretch_ratio, 0.95);
        assert_eq!(p(&["--gap-stretch-ratio", "1.2"]).gap_stretch_ratio, 1.0);
        // 速さだけ付けてもオフのまま
        let o = p(&["--gap-stretch-ratio", "0.9"]);
        assert_eq!(active_ratio(o.gap_stretch, o.gap_stretch_ratio), None);
    }

    #[test]
    fn r136_out_buffer_frames_value() {
        // 0 は付けないのと同じ、32〜8192 はその値
        assert_eq!(out_buffer_frames("0"), Some(None));
        assert_eq!(out_buffer_frames("32"), Some(Some(32)));
        assert_eq!(out_buffer_frames("256"), Some(Some(256)));
        assert_eq!(out_buffer_frames(" 512 "), Some(Some(512)));
        assert_eq!(out_buffer_frames("8192"), Some(Some(8192)));
        // 数でない・小さすぎる・大きすぎる値は断る（使い方を出して終わる）
        for bad in ["", "abc", "-1", "256.0", "1", "31", "8193", "100000"] {
            assert_eq!(out_buffer_frames(bad), None, "{bad}");
        }
        let o = p(&[]);
        assert_eq!(o.mic_gap, 2_500);
        assert_eq!((o.inbox_every, o.inbox_after_talk), (30, 20));
        assert!(o.quiet.is_some());
        assert!(!o.drop_trivial && !o.trivial_acoustic && !o.llm_stream && !o.log_text);
        assert!(o.memory_dir.is_none() && !o.memory_daily && !o.memory_rollup && !o.memory_recall);
        assert!(!o.memory_forget_voice, "r59: 声の忘れては既定オフ");
        assert!(!o.memory_diary_voice, "日記の読み上げは既定オフ");
        assert!(!o.memory_reflect, "会話の印は既定オフ");
        assert!(!o.memory_mood && o.llm_opt.style.mood.is_none(), "機嫌の持ち越しは既定オフ");
        assert!(!o.memory_impression, "印象は既定オフ");
        assert!(o.ext_events.is_none());
        assert!(!o.barge_in, "r54: 割り込みは既定オフ");
        assert_eq!(o.barge, desk_companion_app::barge::BargeIn::default());
        assert!(!o.radio_briefing, "r55: ラジオの一言は既定オフ");
        assert!(!o.music, "音楽は既定オフ");
        assert!(!o.touch, "なでる・つつくは既定オフ");
        let t = p(&["--touch", "--turns", "1"]);
        assert!(t.touch && !t.music);
        assert_eq!(t.turns, Some(1), "--touch は値を取らない");
        assert!(!o.heard_doubt, "聞き取りの疑いは既定オフ");
        let h = p(&["--heard-doubt", "--turns", "1"]);
        assert!(h.heard_doubt && !h.touch);
        assert_eq!(h.turns, Some(1), "--heard-doubt は値を取らない");
        let music_on = p(&["--music", "--turns", "1"]);
        assert!(music_on.music);
        assert!(music_on.llm_opt.style.music, "r171: --music なら返事の指示に機能案内を足す");
        assert!(!music_on.llm_opt.style.task_ask);
        assert_eq!(music_on.turns, Some(1), "--music は値を取らない");
        assert!(
            !o.grokbot_digest && o.grokbot_dir.is_none() && o.grokbot_state.is_none(),
            "r109: Grok Bot のまとめは既定オフ"
        );
        assert!(o.pomodoro, "r107: ポモドーロは既定オン（始めるのは声か F）");
        assert_eq!(
            o.pomodoro_cfg,
            desk_companion_app::pomodoro::PomodoroCfg::default()
        );
        assert!(!o.pomodoro_state_off && o.pomodoro_cfg.state_file.is_none());
        assert!(!o.wake_sound, "r74: 音の近さの照合は既定オフ");
        assert!(
            !o.early_end && !o.filler,
            "r77: 話し終えの下見・つなぎの言葉は既定オフ"
        );
        assert!(!o.early_reply, "r78: 先回りの返事は既定オフ");
        assert_eq!(o.listen_long_ms, 0, "r118: 長い話しかけは既定オフ");
        assert_eq!(o.ep_cfg.long_ms, 0);
        assert_eq!(o.ep_cfg.max_ms, 15_000);
        assert_eq!(p(&["--listen-long-ms", "45000"]).listen_long_ms, 45_000);
        assert_eq!(p(&["--listen-long-ms", "0"]).listen_long_ms, 0);
        assert!(
            !o.barge_bc && o.barge_decide_ms == 800,
            "r79: 聞き分けは既定オフ"
        );
        assert!(o.listen_bc, "r135: 聞いている間のあいづちは既定オン");
        assert_eq!(o.bc_level, desk_companion_app::run::BcLevel::Low);
        assert!(!p(&["--no-backchannel"]).listen_bc);
        assert!(!p(&["--listen-backchannel", "--no-backchannel"]).listen_bc);
        assert_eq!(
            p(&["--backchannel-level", "high"]).bc_level,
            desk_companion_app::run::BcLevel::High
        );
        assert_eq!(
            p(&["--backchannel-level", "mid"]).bc_level,
            desk_companion_app::run::BcLevel::Mid
        );
        assert!(o.delegate_search.is_none(), "r81: 調べものは既定オフ");
        assert!(!o.delegate_auto, "頼みなしの調べものは既定オフ");
        let a = p(&["--delegate-auto", "--turns", "1"]);
        assert!(a.delegate_auto);
        assert_eq!(a.turns, Some(1), "--delegate-auto は値を取らない");
        assert!(
            o.context_on && o.place.is_none(),
            "r84: 日付は既定で添える・場所は設定したときだけ"
        );
        assert!(!p(&["--no-context"]).context_on);
        assert!(o.weather.is_none(), "r85: 天気予報は既定オフ");
        assert!(p(&["--listen-backchannel"]).listen_bc);
        assert!(p(&["--early-reply"]).early_reply);
        assert_eq!(
            (o.early_ms, o.hang_incomplete, o.filler_delay_ms),
            (250, 1_200, 2_000)
        );
        let e = p(&["--early-end", "--hang-incomplete", "1500", "--filler"]);
        assert!(e.early_end && e.filler && e.hang_incomplete == 1_500);
        assert!(
            o.wake_follow.is_none(),
            "r76: 会話の続きの窓は wake.rs の既定（8 秒）"
        );
        assert_eq!(p(&["--wake-follow", "0"]).wake_follow, Some(0.0));
        assert!(p(&["--wake-sound"]).wake_sound);
        assert!(p(&["--wake-log-text"]).wake_log_text);
        let l = p(&[
            "--window-resizable",
            "--window-borderless",
            "--window-pos",
            "-1440,0",
        ])
        .look;
        assert!(l.resizable && l.borderless && !l.topmost);
        assert_eq!(l.pos, Some((-1440, 0)));
        assert_eq!(o.window_fps, 30);
        assert_eq!(p(&["--window-fps", "60"]).window_fps, 60);
        assert_eq!(o.window_idle_fps, 15);
        assert_eq!(p(&["--window-idle-fps", "0"]).window_idle_fps, 0);
        assert_eq!((o.window_threads, o.window_idle_threads), (4, 1));
        assert_eq!(p(&["--window-threads", "12"]).window_threads, 12);
        assert_eq!(p(&["--window-idle-threads", "2"]).window_idle_threads, 2);
        assert_eq!(
            p(&["--haas-keywords", "ルナ"]).haas_keywords.as_deref(),
            Some("ルナ")
        );
        assert_eq!(o.radio_at_min, 8 * 60);
        assert!(o.iopts.melt_retry, "r27 から既定オン");
        assert!(o.llm_opt.style.stream.is_none());
        assert_eq!(o.caption, IRODORI_CAPTION);
    }

    #[test]
    fn haas_device_flag() {
        assert!(p(&["--turns", "1"]).haas_device.is_none());
        assert_eq!(p(&["--haas-device", "cpu", "--turns", "1"]).haas_device.as_deref(), Some("cpu"));
        assert_eq!(p(&["--haas-device", "GPU", "--turns", "1"]).haas_device.as_deref(), Some("gpu"));
        assert_eq!(p(&["--haas-device", "auto", "--turns", "1"]).haas_device.as_deref(), Some("auto"));
    }

    #[test]
    fn flags_and_values() {
        let o = p(&[
            "--haas",
            "lib",
            "m.gguf",
            "--mic-wav",
            "a.wav",
            "b.wav",
            "--size",
            "300x200",
            "--no-melt-retry",
            "--hold-first",
            "--quiet",
            "off",
            "--log-text",
            "--mouth-voice-level",
            "--avoid-short",
            "prompt,check",
            "--turns",
            "2",
        ]);
        assert_eq!(o.haas, Some(("lib".into(), "m.gguf".into())));
        assert_eq!(
            o.mic_wavs,
            vec![PathBuf::from("a.wav"), PathBuf::from("b.wav")]
        );
        assert_eq!((o.w, o.h), (300, 200));
        assert!(!o.iopts.melt_retry);
        assert_eq!(o.hold_first_ms, 600);
        assert!(o.quiet.is_none());
        assert!(o.log_text && o.iopts.log_text);
        assert!(o.mouth_voice_level);
        let a = o.llm_opt.style.avoid_short.unwrap();
        assert!(a.prompt && a.check && !a.grammar);
        assert_eq!(a.min_chars, 8);
        assert_eq!(o.turns, Some(2));
    }

    #[test]
    fn barge_in_flags() {
        let o = p(&[
            "--barge-in",
            "--barge-in-guard-ms",
            "600",
            "--barge-in-db",
            "-25",
        ]);
        assert!(o.barge_in);
        assert_eq!(o.barge.guard_ms, 600);
        assert_eq!(o.barge.min_db, -25.0);
        // 値だけでは有効にならない
        assert!(!p(&["--barge-in-db", "-25"]).barge_in);
    }

    #[test]
    fn memory_recall_flag() {
        let o = p(&["--memory-recall", "--turns", "1"]);
        assert!(o.memory_recall && !o.memory_rollup && !o.memory_daily);
        assert_eq!(o.turns, Some(1), "値を取らない");
        let o = p(&["--memory-diary-voice", "--web-view", "0.0.0.0:8765", "--web-view-memory"]);
        assert!(o.memory_diary_voice && o.web_view.as_ref().is_some_and(|w| w.memory));
        assert!(!p(&["--web-view", "0.0.0.0:8765"]).web_view.unwrap().memory, "記憶の頁は既定オフ");
        assert!(!p(&["--web-view", "0.0.0.0:8765"]).web_view.unwrap().all_audio, "全音声配信は既定オフ");
        assert!(p(&["--web-view", "0.0.0.0:8765", "--web-view-all-audio"]).web_view.unwrap().all_audio);
        let o = p(&["--memory-forget-voice", "--turns", "1"]);
        assert!(o.memory_forget_voice && !o.memory_recall);
        assert_eq!(o.turns, Some(1));
        let o = p(&["--memory-reflect", "--turns", "1"]);
        assert!(o.memory_reflect && !o.memory_forget_voice);
        assert_eq!(o.turns, Some(1), "値を取らない");
        let o = p(&["--memory-mood", "--turns", "1"]);
        assert!(o.memory_mood && !o.memory_reflect);
        assert_eq!(o.turns, Some(1), "値を取らない");
        assert_eq!(o.llm_opt.style.mood.as_ref().map(|t| t.load(std::sync::atomic::Ordering::Relaxed)), Some(0));
        let o = p(&["--tone", "spicy", "--tone-state", "/T/tone.txt", "--turns", "1"]);
        assert_eq!((o.tone, o.tone_state.clone()), (Some(desk_companion_app::tone::Level::Spicy), Some(PathBuf::from("/T/tone.txt"))));
        assert_eq!(o.llm_opt.style.tone.as_ref().map(|t| t.load(std::sync::atomic::Ordering::Relaxed)), Some(2));
        assert!(p(&["--turns", "1"]).llm_opt.style.tone.is_none(), "毒の強さは既定オフ");
        let o = p(&["--memory-notes", "/T/notes", "--turns", "1"]);
        assert_eq!(o.memory_notes, Some(PathBuf::from("/T/notes")));
        assert!(p(&["--turns", "1"]).memory_notes.is_none(), "調べものメモは既定オフ");
        let o = p(&["--memory-impression", "--turns", "1"]);
        assert!(o.memory_impression && !o.memory_reflect);
        assert_eq!(o.turns, Some(1), "値を取らない");
    }

    #[test]
    fn radio_flags() {
        let o = p(&["--radio-at", "07:30"]);
        assert!(!o.radio_briefing, "--radio-at だけでは入らない");
        assert_eq!(o.radio_at_min, 450);
        let o = p(&["--radio-briefing", "--turns", "1"]);
        assert!(o.radio_briefing);
        assert_eq!((o.radio_at_min, o.turns), (480, Some(1)));
        assert!(
            o.radio_state.is_none() && !o.radio_state_off,
            "r121: 既定は main が決める"
        );
        let o = p(&["--radio-state", "/tmp/r.txt"]);
        assert_eq!(o.radio_state, Some(PathBuf::from("/tmp/r.txt")));
        let o = p(&["--radio-state", "off"]);
        assert!(o.radio_state_off && o.radio_state.is_none());
    }

    #[test]
    fn evening_recap_flags() {
        let def = Args::default();
        assert!(!def.evening_recap);
        assert_eq!(def.evening_recap_at_min, 21 * 60 + 30);
        assert!(def.evening_recap_state.is_none() && !def.evening_recap_state_off);

        let o = p(&["--evening-recap-at", "21:15"]);
        assert!(
            !o.evening_recap,
            "--evening-recap-at だけでは有効にならない"
        );
        assert_eq!(o.evening_recap_at_min, 21 * 60 + 15);

        let o = p(&["--evening-recap", "--turns", "1"]);
        assert!(o.evening_recap);
        assert_eq!((o.evening_recap_at_min, o.turns), (21 * 60 + 30, Some(1)));

        let o = p(&["--evening-recap-state", "/tmp/evening.txt"]);
        assert_eq!(
            o.evening_recap_state,
            Some(PathBuf::from("/tmp/evening.txt"))
        );
        assert!(!o.evening_recap_state_off);

        let o = p(&["--evening-recap-state", "off"]);
        assert!(o.evening_recap_state_off && o.evening_recap_state.is_none());
    }

    #[test]
    fn shiori_night_flags_default_off() {
        let def = Args::default();
        assert!(!def.shiori_night);
        assert!(def.shiori_model.is_none() && def.shiori_unidic.is_none());
        assert_eq!(def.shiori_margin_min, 90);
        assert_eq!(def.shiori_timeout_min, 20);
        assert_eq!(def.shiori_start_delay_min, 5);
        assert_eq!(def.shiori_min_free_pct, 10);
        assert_eq!(def.shiori_min_free_mb, 0);
        assert!(def.shiori_window.is_none());
        let o = p(&[
            "--shiori-min-free-pct",
            "15",
            "--shiori-min-free-mb",
            "2000",
            "--turns",
            "1",
        ]);
        assert_eq!((o.shiori_min_free_pct, o.shiori_min_free_mb, o.turns), (15, 2000, Some(1)));
        let o = p(&["--shiori-model", "/tmp/model"]);
        assert!(!o.shiori_night, "--shiori-model だけでは有効にならない");
        let o = p(&[
            "--shiori-night",
            "--shiori-model",
            "/tmp/model",
            "--shiori-unidic",
            "/tmp/dic",
            "--shiori-margin-min",
            "60",
            "--shiori-timeout-min",
            "10",
            "--turns",
            "1",
        ]);
        assert!(o.shiori_night);
        assert_eq!(o.shiori_model, Some(PathBuf::from("/tmp/model")));
        assert_eq!(o.shiori_unidic, Some(PathBuf::from("/tmp/dic")));
        assert_eq!((o.shiori_margin_min, o.shiori_timeout_min, o.turns), (60, 10, Some(1)));
        let o = p(&["--shiori-window", "01:00-06:00", "--turns", "1"]);
        assert_eq!(
            o.shiori_window.map(|w| (w.start_min, w.end_min)),
            Some((60, 6 * 60))
        );
        assert!(!o.shiori_night, "--shiori-window だけでは有効にならない");
        assert_eq!(o.turns, Some(1));
    }

    #[test]
    fn pomodoro_flags() {
        let o = p(&["--pomodoro-work", "30"]);
        assert!(o.pomodoro, "既定オンなので --pomodoro-work だけで効く");
        assert_eq!(o.pomodoro_cfg.work_min, 30);
        let o = p(&["--no-pomodoro", "--turns", "1"]);
        assert!(!o.pomodoro);
        assert_eq!(o.turns, Some(1), "--no-pomodoro は値を取らない");
        // 後から書いた方が勝つ（--melt-retry / --no-melt-retry と同じ）
        assert!(p(&["--no-pomodoro", "--pomodoro"]).pomodoro);
        assert!(!p(&["--pomodoro", "--no-pomodoro"]).pomodoro);
        let o = p(&[
            "--pomodoro",
            "--pomodoro-work",
            "30",
            "--pomodoro-break",
            "5",
            "--pomodoro-long-break",
            "20",
            "--pomodoro-cycles",
            "3",
            "--pomodoro-state",
            "/tmp/p.tsv",
            "--turns",
            "1",
        ]);
        assert!(o.pomodoro);
        let c = &o.pomodoro_cfg;
        assert_eq!(
            (c.work_min, c.break_min, c.long_break_min, c.cycles),
            (30, 5, 20, 3)
        );
        assert_eq!(c.state_file, Some(PathBuf::from("/tmp/p.tsv")));
        assert_eq!(o.turns, Some(1), "--pomodoro は値を取らない");
        let o = p(&["--pomodoro", "--pomodoro-state", "off"]);
        assert!(o.pomodoro_state_off && o.pomodoro_cfg.state_file.is_none());
    }

    #[test]
    fn stream_split_follows_voice() {
        let o = p(&["--llm-stream"]);
        assert_eq!(o.llm_opt.style.stream, Some((4, 4)));
        let o = p(&["--llm-stream", "--irodori", "x.sh", "--split-min", "6"]);
        assert_eq!(o.llm_opt.style.stream, Some((6, 6)));
    }

    #[test]
    fn grokbot_flags() {
        let o = p(&["--grokbot-dir", "/tmp/g"]);
        assert!(!o.grokbot_digest, "--grokbot-dir だけでは入らない");
        assert_eq!(o.grokbot_dir, Some(PathBuf::from("/tmp/g")));
        let o = p(&["--grokbot-digest", "--turns", "1"]);
        assert!(o.grokbot_digest);
        assert_eq!(o.turns, Some(1), "--grokbot-digest は値を取らない");
        let o = p(&["--grokbot-digest", "--grokbot-state", "/tmp/s.tsv"]);
        assert_eq!(o.grokbot_state, Some(PathBuf::from("/tmp/s.tsv")));
        // r117: 夜のメールの取り置き（既定オフ。値を取らない）と、朝の一言を待つ分
        assert!(!p(&[]).ext_night_mail_hold);
        assert_eq!(p(&[]).ext_night_mail_wait_min, 120);
        let o = p(&["--ext-night-mail-hold", "--turns", "1"]);
        assert!(o.ext_night_mail_hold);
        assert_eq!(o.turns, Some(1), "--ext-night-mail-hold は値を取らない");
        assert_eq!(
            p(&["--ext-night-mail-wait", "30"]).ext_night_mail_wait_min,
            30
        );
        let o = p(&["--ask-mailcal", "--turns", "1"]);
        assert!(o.ask_mailcal);
        assert_eq!(o.turns, Some(1), "--ask-mailcal は値を取らない");
        assert!(p(&[]).ask_mailcal, "r112: 既定でオン");
        let o = p(&["--no-ask-mailcal", "--turns", "1"]);
        assert!(!o.ask_mailcal);
        assert_eq!(o.turns, Some(1), "--no-ask-mailcal は値を取らない");
        let o = p(&["--grokbot-state", "off"]);
        assert!(o.grokbot_state_off && o.grokbot_state.is_none());
    }
    #[test]
    fn mic_reopen_is_on_by_default_and_later_flag_wins() {
        assert!(p(&[]).mic_reopen);
        assert!(!p(&["--no-mic-reopen"]).mic_reopen);
        assert!(p(&["--no-mic-reopen", "--mic-reopen"]).mic_reopen);
        assert!(!p(&["--mic-reopen", "--no-mic-reopen"]).mic_reopen);
        let o = p(&["--no-mic-reopen", "--turns", "1"]);
        assert_eq!(o.turns, Some(1), "--no-mic-reopen は値を取らない");
    }

    #[test]
    fn room_cam_and_watch_flags() {
        let d = p(&[]);
        assert!(d.room_cam.is_none());
        let rc = p(&["--room-cam", "/tmp/cam.sock"]);
        assert_eq!(rc.room_cam.as_deref(), Some(std::path::Path::new("/tmp/cam.sock")));
        assert_eq!(rc.llm_opt.style.room_cam.as_deref(), Some(std::path::Path::new("/tmp/cam.sock")));
        assert!(!d.room_watch);
        let rw = p(&["--room-cam", "/tmp/cam.sock", "--room-watch", "--room-watch-min", "20", "--turns", "1"]);
        assert!(rw.room_watch);
        assert_eq!(rw.room_watch_min, 20);
    }

    #[test]
    fn r150_background_flags() {
        let d = p(&[]);
        assert!(d.background_dir.is_none(), "r150: 背景は既定オフ");
        assert_eq!(
            d.background_hours,
            desk_companion_app::backdrop::DayBands {
                morning_h: 5,
                day_h: 10,
                night_h: 17,
            }
        );
        assert_eq!(d.background_fade_ms, 1200);

        // hours / fade-ms だけでは有効にならない
        let o = p(&["--background-hours", "6,11,18", "--background-fade-ms", "0"]);
        assert!(o.background_dir.is_none());
        assert_eq!(
            o.background_hours,
            desk_companion_app::backdrop::DayBands {
                morning_h: 6,
                day_h: 11,
                night_h: 18,
            }
        );
        assert_eq!(o.background_fade_ms, 0);

        let o = p(&[
            "--background-dir",
            "/tmp/bg",
            "--background-hours",
            "4,9,18",
            "--background-fade-ms",
            "500",
        ]);
        assert_eq!(o.background_dir, Some(PathBuf::from("/tmp/bg")));
        assert_eq!(
            o.background_hours,
            desk_companion_app::backdrop::DayBands {
                morning_h: 4,
                day_h: 9,
                night_h: 18,
            }
        );
        assert_eq!(o.background_fade_ms, 500);
    }

    /// r138: 常駐（scripts/app-run.sh の live の既定 ＋ autostart/run-all.sh の live）の引数一式。値は置き換えた仮のもの
    fn resident() -> Vec<&'static str> {
        vec![
            "--haas",
            "/T/haas/libspeech.dylib",
            "/T/haas/model.gguf",
            "--window",
            "/T/m.model3.json",
            "--core",
            "/T/core.dylib",
            "--idle",
            "/T/IDLE.motion3.json",
            "--irodori",
            "/P/scripts/irodori-voice-mac.sh",
            "--start-db",
            "6",
            "--log",
            "/T/logs/live.log",
            "--early-end",
            "--early-reply",
            "--filler",
            "--barge-in",
            "--barge-backchannel",
            "--listen-backchannel",
            "--delegate-search",
            "/P/scripts/web-search.sh",
            "--weather",
            "/P/scripts/weather-jma.sh",
            "--llm-system",
            "指示の文",
            "--llm-examples",
            "marked",
            "--haas-keywords",
            "ルナ",
            "--wake-log-text",
            "--hold-fragments",
            "--wake-tail",
            "--llm-history",
            "40",
            "--llm-slot",
            "0",
            "--llm-ext-slot",
            "1",
            "--llm-keep-warm",
            "240",
            "--morning-agenda",
            "/T/cal/agenda-today.txt",
            "--memory-dir",
            "/T/mem",
            "--memory-daily",
            "--memory-rollup",
            "--memory-dream",
            "/T/obsidian/CompanionNotes",
            "--log-text",
            "--window-resizable",
            "--window-follow-extra",
            "--upper",
            "0.4",
            "--web-view",
            "0.0.0.0:8765",
            "--web-view-story-audio",
            "--web-view-token",
            "off",
            "--story",
            "--story-pick",
            "2",
            "--story-prepare",
            "5",
            "--story-prepare-dir",
            "/T/voice-prepared",
            "--ext-events",
            "/tmp/desk-companion-ext.sock",
            "--ext-quiet",
            "22:00-07:00",
            "--ext-log",
            "/T/logs/ext.log",
            "--radio-briefing",
            "--grokbot-digest",
            "--ask-mailcal",
            "--ext-night-mail-hold",
            "--listen-long-ms",
            "45000",
            "--memory-recall",
            "--memory-forget-voice",
            "--mouth-voice-level",
        ]
    }

    /// 常駐の引数一式で決まるもの（設定ファイルの有無で比べる）
    fn resident_view(o: &Args) -> String {
        format!(
            "{:?}",
            (
                (
                    &o.haas,
                    &o.window,
                    &o.core,
                    &o.idle,
                    &o.irodori,
                    o.ep_cfg.start_db,
                    &o.log_path
                ),
                (
                    o.early_end,
                    o.early_reply,
                    o.filler,
                    o.barge_in,
                    o.barge_bc,
                    o.listen_bc
                ),
                (
                    &o.delegate_search,
                    &o.weather,
                    &o.llm_opt.style.system,
                    &o.llm_examples,
                    &o.haas_keywords
                ),
                (
                    o.wake_log_text,
                    o.hold_fragments,
                    o.wake_tail,
                    o.llm_history,
                    o.llm_opt.slot,
                    o.llm_opt.ext_slot
                ),
                (
                    o.llm_keep_warm_s,
                    &o.morning_agenda,
                    &o.memory_dir,
                    o.memory_daily,
                    o.memory_rollup,
                    &o.memory_dream
                ),
                (
                    o.log_text,
                    o.look.resizable,
                    o.look.follow_extra,
                    o.upper,
                    o.web_view.is_some(),
                    o.story.is_some()
                ),
                (
                    &o.ext_events,
                    &o.ext_log,
                    o.radio_briefing,
                    o.grokbot_digest,
                    o.ask_mailcal,
                    o.ext_night_mail_hold
                ),
                (
                    o.listen_long_ms,
                    o.memory_recall,
                    o.memory_forget_voice,
                    o.mouth_voice_level,
                    o.turns
                ),
            )
        )
    }

    #[test]
    fn llm_lora_flag_sets_reply_adapters() {
        assert!(p(&[]).llm_opt.style.lora.is_empty());
        assert_eq!(p(&["--llm-lora", "0:0.7"]).llm_opt.style.lora, vec![(0, 0.7)]);
        assert!(!p(&["--llm-lora", "0:0.3"]).llm_opt.style.lora_down);
        assert!(p(&["--llm-lora", "0:0.3", "--llm-lora-when", "down"]).llm_opt.style.lora_down);
        assert!(p(&[]).llm_opt.style.plan.is_none());
        assert_eq!(p(&["--plan-critique", "on"]).llm_opt.style.plan.map(|v| v.len()), Some(8));
        assert!(p(&["--plan-critique", "on", "--plan-critique", "off"]).llm_opt.style.plan.is_none());
    }

    #[test]
    fn examples_file_replaces_default_examples() {
        let f = concat!(env!("CARGO_MANIFEST_DIR"), "/../prompts/examples-v6.jsonl");
        let o = p(&["--llm-examples-file", f, "--llm-examples", "marked"]);
        assert_eq!(o.llm_opt.style.examples.len(), 5);
        assert_ne!(o.llm_opt.style.examples, desk_companion_app::llm::default_examples());
        assert!(o.llm_opt.style.example_mark.is_some());
        let o = p(&["--llm-examples", "inline", "--llm-examples-file", f]);
        assert!(o.llm_opt.style.examples.is_empty());
        assert!(o.llm_opt.style.system.contains("しょうがないな"));
    }

    #[test]
    fn r138_resident_flags_parse_as_before() {
        let o = p(&resident());
        assert_eq!(
            o.haas,
            Some((
                PathBuf::from("/T/haas/libspeech.dylib"),
                PathBuf::from("/T/haas/model.gguf")
            ))
        );
        assert_eq!(
            o.irodori.as_deref(),
            Some("/P/scripts/irodori-voice-mac.sh")
        );
        assert_eq!(o.ep_cfg.start_db, 6.0);
        assert!(o.early_end && o.early_reply && o.filler && o.barge_in && o.barge_bc);
        assert!(o.listen_bc && o.ask_mailcal, "非推奨の引数も前と同じくオン");
        assert_eq!(o.llm_opt.style.system, "指示の文");
        assert_eq!(o.llm_examples.as_deref(), Some("marked"));
        assert!(o.llm_opt.style.example_mark.is_some());
        assert_eq!(
            (o.llm_history, o.llm_opt.slot, o.llm_opt.ext_slot),
            (40, Some(0), Some(1))
        );
        assert_eq!(o.llm_keep_warm_s, 240);
        assert!(o.memory_daily && o.memory_rollup && o.memory_recall && o.memory_forget_voice);
        assert_eq!(
            o.memory_dream,
            Some(PathBuf::from("/T/obsidian/CompanionNotes"))
        );
        assert!(o.log_text && o.look.resizable && o.look.follow_extra);
        assert_eq!(o.upper, 0.4);
        assert!(o.web_view.is_some() && o.story.is_some());
        assert_eq!(
            o.ext_events,
            Some(PathBuf::from("/tmp/desk-companion-ext.sock"))
        );
        assert!(
            o.radio_briefing && o.grokbot_digest && o.ext_night_mail_hold && o.mouth_voice_level
        );
        assert_eq!(o.listen_long_ms, 45_000);
        assert_eq!(o.turns, None);
        // 非推奨の 2 つだけを、1 つにつき 1 行
        assert_eq!(
            o.notes,
            vec![
                crate::config::deprecation("--listen-backchannel")
                    .unwrap()
                    .to_string(),
                crate::config::deprecation("--ask-mailcal")
                    .unwrap()
                    .to_string(),
            ]
        );
    }

    #[test]
    fn r138_deprecated_flags_accepted_and_noted_once() {
        let o = p(&[
            "--listen-backchannel",
            "--turns",
            "1",
            "--listen-backchannel",
        ]);
        assert!(o.listen_bc);
        assert_eq!(o.turns, Some(1), "--listen-backchannel は値を取らない");
        assert_eq!(o.notes.len(), 1, "2 回付けても 1 行");
        assert!(o.notes[0].starts_with("非推奨の引数 --listen-backchannel"));
        // ふるまいは前と同じ（後から書いた方が勝つ）
        assert!(!p(&["--listen-backchannel", "--no-backchannel"]).listen_bc);
        assert!(!p(&["--ask-mailcal", "--no-ask-mailcal"]).ask_mailcal);
        assert!(p(&["--no-ask-mailcal", "--ask-mailcal"]).ask_mailcal);
        // 使わなければ何も出ない
        assert!(p(&[]).notes.is_empty());
        assert!(p(&[
            "--no-backchannel",
            "--no-ask-mailcal",
            "--barge-backchannel"
        ])
        .notes
        .is_empty());
    }

    fn tmp_file(name: &str, body: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dc-r138-{}-{name}", std::process::id()));
        std::fs::write(&d, body).unwrap();
        d
    }

    #[test]
    fn r138_config_file_matches_cli_and_cli_wins() {
        // 常駐の引数一式をファイルに書いても、引数で書いたのと同じに決まる
        let body = r#"
haas = ["/T/haas/libspeech.dylib", "/T/haas/model.gguf"]
window = "/T/m.model3.json"
core = "/T/core.dylib"
idle = "/T/IDLE.motion3.json"
irodori = "/P/scripts/irodori-voice-mac.sh"
start-db = 6
log = "/T/logs/live.log"
early-end = true
early-reply = true
filler = true
barge-in = true
barge-backchannel = true
listen-backchannel = true
delegate-search = "/P/scripts/web-search.sh"
weather = "/P/scripts/weather-jma.sh"
llm-system = "指示の文"
llm-examples = "marked"
haas-keywords = "ルナ"
wake-log-text = true
hold-fragments = true
wake-tail = true
llm-history = 40
llm-slot = 0
llm-ext-slot = 1
llm-keep-warm = 240
morning-agenda = "/T/cal/agenda-today.txt"
memory-dir = "/T/mem"
memory-daily = true
memory-rollup = true
memory-dream = "/T/obsidian/CompanionNotes"
log-text = true
window-resizable = true
window-follow-extra = true
upper = 0.4
web-view = "0.0.0.0:8765"
web-view-story-audio = true
web-view-token = "off"
story = true
story-pick = 2
story-prepare = 5
story-prepare-dir = "/T/voice-prepared"
ext-events = "/tmp/desk-companion-ext.sock"
ext-quiet = "22:00-07:00"
ext-log = "/T/logs/ext.log"
radio-briefing = true
grokbot-digest = true
ask-mailcal = true
ext-night-mail-hold = true
listen-long-ms = 45000
memory-recall = true
memory-forget-voice = true
mouth-voice-level = true
"#;
        let f = tmp_file("resident.toml", body);
        let fs = f.to_string_lossy().to_string();
        let from_file = p(&["--config", &fs]);
        assert_eq!(resident_view(&from_file), resident_view(&p(&resident())));
        assert!(from_file.notes[0].starts_with("設定ファイルを読んだ: "));
        assert!(
            from_file.notes[0].contains("使った 52 個。引数でも書いた 0 個"),
            "{:?}",
            from_file.notes
        );
        assert_eq!(
            from_file.notes.len(),
            3,
            "読んだ ＋ 非推奨 2 つ: {:?}",
            from_file.notes
        );

        // 引数で明示したものが勝つ（値・真偽の両方）
        let o = p(&[
            "--llm-history",
            "8",
            "--config",
            &fs,
            "--no-backchannel",
            "--upper",
            "0.3",
        ]);
        assert_eq!(o.llm_history, 8);
        assert_eq!(o.upper, 0.3);
        assert!(
            !o.listen_bc,
            "ファイルの listen-backchannel より引数の --no-backchannel"
        );
        assert_eq!(o.llm_keep_warm_s, 240, "書かなかったものはファイルの分");
        assert!(o.notes[0].contains("引数でも書いた 2 個"), "{:?}", o.notes);
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn r138_config_unknown_key_is_a_note() {
        let f = tmp_file("unknown.toml", "barge-in = true\nno-such = 3\n");
        let fs = f.to_string_lossy().to_string();
        let o = p(&["--config", &fs]);
        assert!(o.barge_in);
        assert_eq!(o.notes.len(), 2);
        assert_eq!(
            o.notes[1],
            "設定ファイル: 2 行目の no-such は知らない名前なので飛ばした"
        );
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn r156_sleepy_hours_cli_and_off() {
        assert!(p(&[]).sleepy_hours.is_none());
        let o = p(&["--sleepy-hours", "00:30-05:00"]);
        let w = o.sleepy_hours.unwrap();
        assert_eq!(w.start_min, 30);
        assert_eq!(w.end_min, 300);
        assert!(
            p(&["--sleepy-hours", "00:30-05:00", "--sleepy-hours", "off"])
                .sleepy_hours
                .is_none()
        );
    }

    #[test]
    fn r158_task_ask_is_off_by_default_and_parses() {
        let o = p(&[]);
        assert!(!o.task_ask, "r158: 作業の頼みは既定オフ");
        assert!(!o.task_redact, "伏せ字は既定オフ");
        assert!(!o.llm_opt.style.task_ask);
        assert!(!o.llm_opt.style.music);
        assert!(o.task_queue.is_none());
        assert_eq!(o.task_confirm_s, 60);
        let o = p(&[
            "--task-ask",
            "--task-redact",
            "--task-queue",
            "/T/task-queue",
            "--task-confirm-s",
            "90",
        ]);
        assert!(o.task_ask);
        assert!(o.task_redact);
        assert!(o.llm_opt.style.task_ask, "r171: --task-ask なら返事の指示に機能案内を足す");
        assert!(!o.llm_opt.style.music);
        assert_eq!(o.task_queue, Some(PathBuf::from("/T/task-queue")));
        assert_eq!(o.task_confirm_s, 90);
        // --task-ask 無しで --task-redact だけ付けてもエラーにしない
        let o = p(&["--task-redact", "--turns", "1"]);
        assert!(o.task_redact && !o.task_ask);
        assert_eq!(o.turns, Some(1), "--task-redact は値を取らない");
        // 調べもの（r81）とは別の引数
        assert!(o.delegate_search.is_none());
    }

    #[test]
    fn r161_asr_fix_is_off_by_default_and_parses() {
        let o = p(&[]);
        assert!(!o.llm_opt.asr_fix, "r161: 聞き取りの直しは既定オフ");
        assert_eq!(o.llm_opt.asr_fix_ms, 350);
        assert_eq!(
            o.llm_opt.asr_fix_ms,
            desk_companion_app::asr_fix::DEFAULT_MS
        );
        assert_eq!(o.llm_opt.asr_fix_slot, None);
        let o = p(&["--asr-fix", "--asr-fix-ms", "300", "--asr-fix-slot", "2"]);
        assert!(o.llm_opt.asr_fix);
        assert_eq!(o.llm_opt.asr_fix_ms, 300);
        assert_eq!(o.llm_opt.asr_fix_slot(), Ok(Some(2)));
        // 既定はイベントのスロット（常駐の --llm-slot 0 --llm-ext-slot 1 なら 1）
        let o = p(&["--asr-fix", "--llm-slot", "0", "--llm-ext-slot", "1"]);
        assert_eq!(o.llm_opt.asr_fix_slot(), Ok(Some(1)));
        // 会話のスロットとは同じにしない
        let o = p(&["--asr-fix", "--llm-slot", "0", "--asr-fix-slot", "0"]);
        assert!(o.llm_opt.asr_fix_slot().is_err());
        let o = p(&["--asr-fix", "--llm-slot", "1", "--llm-ext-slot", "1"]);
        assert!(o.llm_opt.asr_fix_slot().is_err());
        // どちらも無ければ llama-server に任せる
        assert_eq!(p(&["--asr-fix"]).llm_opt.asr_fix_slot(), Ok(None));
        // --no-llm と一緒でも読める（直しは立てない。main の make_asr_fix）
        let o = p(&["--asr-fix", "--no-llm"]);
        assert!(o.llm_opt.asr_fix && o.llm_opt.no_llm);
        assert!(crate::setup::make_asr_fix(
            &o.llm_opt,
            &mut desk_companion_app::run::Logger::new(None, std::time::Instant::now())
        )
        .is_none());
    }

    #[test]
    fn r159_script_read_is_off_by_default_and_parses() {
        let o = p(&[]);
        assert!(!o.script_read, "r159: 台本の読み上げは既定オフ");
        assert!(o.script_dir.is_none());
        let o = p(&["--script-read", "--script-dir", "/T/scripts"]);
        assert!(o.script_read);
        assert_eq!(o.script_dir, Some(PathBuf::from("/T/scripts")));
        // おやすみモード（r97）は付かない
        assert!(o.story.is_none());
        // --web-view が要り、合言葉は off では断る
        assert!(script_read_web_err(o.web_view.as_ref()).is_some());
        let o = p(&[
            "--script-read",
            "--web-view",
            "0.0.0.0:8765",
            "--web-view-token",
            "off",
        ]);
        assert!(script_read_web_err(o.web_view.as_ref()).is_some_and(|e| e.contains("off")));
        let o = p(&["--script-read", "--web-view", "0.0.0.0:8765"]);
        assert_eq!(
            script_read_web_err(o.web_view.as_ref()),
            None,
            "既定の合言葉のファイル"
        );
        let o = p(&[
            "--script-read",
            "--web-view",
            "0.0.0.0:8765",
            "--web-view-token",
            "/T/tok",
        ]);
        assert_eq!(script_read_web_err(o.web_view.as_ref()), None);
    }

    #[test]
    fn memory_guard_flags_and_config() {
        let def = p(&[]);
        assert!(!def.memory_guard, "既定オフ");
        assert!(def.memory_avoid.is_empty());
        assert_eq!(
            def.memory_avoid_margin_min,
            desk_companion_app::memory::guard::DEFAULT_MARGIN_MIN
        );
        assert!(def.memory_busy_file.is_none());
        assert_eq!(
            def.memory_busy_stale_min,
            desk_companion_app::memory::guard::DEFAULT_BUSY_STALE_MIN
        );

        // 補助引数だけでは有効にならない
        let sub = p(&[
            "--memory-avoid",
            "02:00-05:00",
            "--memory-avoid-margin-min",
            "15",
            "--memory-busy-file",
            "/tmp/busy.mark",
            "--memory-busy-stale-min",
            "5",
        ]);
        assert!(!sub.memory_guard);
        assert_eq!(
            sub.memory_avoid,
            vec![QuietSpan::parse("02:00-05:00").unwrap()]
        );
        assert_eq!(sub.memory_avoid_margin_min, 15);
        assert_eq!(sub.memory_busy_file, Some(PathBuf::from("/tmp/busy.mark")));
        assert_eq!(sub.memory_busy_stale_min, 5);

        // 5 つの引数すべてと --memory-avoid の繰り返し
        let o = p(&[
            "--memory-guard",
            "--turns",
            "1",
            "--memory-avoid",
            "01:00-06:00",
            "--memory-avoid",
            "13:00-14:00",
            "--memory-avoid-margin-min",
            "20",
            "--memory-busy-file",
            "/tmp/model.busy",
            "--memory-busy-stale-min",
            "7",
        ]);
        assert!(o.memory_guard);
        assert_eq!(o.turns, Some(1), "--memory-guard は値を取らない");
        assert_eq!(
            o.memory_avoid,
            vec![
                QuietSpan::parse("01:00-06:00").unwrap(),
                QuietSpan::parse("13:00-14:00").unwrap(),
            ]
        );
        assert_eq!(o.memory_avoid_margin_min, 20);
        assert_eq!(o.memory_busy_file, Some(PathBuf::from("/tmp/model.busy")));
        assert_eq!(o.memory_busy_stale_min, 7);

        // 設定ファイルからも読める（配列・単一文字列とも）
        let f = tmp_file(
            "mem-guard.toml",
            "memory-guard = true\n\
             memory-avoid = [\"01:00-06:00\", \"22:30-23:30\"]\n\
             memory-avoid-margin-min = 25\n\
             memory-busy-file = \"/tmp/cfg.busy\"\n\
             memory-busy-stale-min = 12\n",
        );
        let fs = f.to_string_lossy().to_string();
        let cfg = p(&["--config", &fs]);
        assert!(cfg.memory_guard);
        assert_eq!(
            cfg.memory_avoid,
            vec![
                QuietSpan::parse("01:00-06:00").unwrap(),
                QuietSpan::parse("22:30-23:30").unwrap(),
            ]
        );
        assert_eq!(cfg.memory_avoid_margin_min, 25);
        assert_eq!(cfg.memory_busy_file, Some(PathBuf::from("/tmp/cfg.busy")));
        assert_eq!(cfg.memory_busy_stale_min, 12);
        assert_eq!(cfg.notes.len(), 1, "知らない名前は出ない: {:?}", cfg.notes);
        let _ = std::fs::remove_file(&f);

        let f1 = tmp_file(
            "mem-guard-one.toml",
            "memory-guard = true\nmemory-avoid = \"03:00-04:00\"\n",
        );
        let fs1 = f1.to_string_lossy().to_string();
        let cfg1 = p(&["--config", &fs1]);
        assert!(cfg1.memory_guard);
        assert_eq!(
            cfg1.memory_avoid,
            vec![QuietSpan::parse("03:00-04:00").unwrap()]
        );
        let _ = std::fs::remove_file(&f1);
    }

    #[test]
    fn memory_keep_versions_flag_is_off_by_default_and_a_switch() {
        assert!(!p(&[]).memory_keep_versions, "既定オフ");
        let o = p(&["--memory-keep-versions", "--turns", "1"]);
        assert!(o.memory_keep_versions);
        assert_eq!(o.turns, Some(1), "--memory-keep-versions は値を取らない");

        let f = tmp_file("mem-keep-versions.toml", "memory-keep-versions = true\n");
        let fs = f.to_string_lossy().to_string();
        let cfg = p(&["--config", &fs]);
        assert!(cfg.memory_keep_versions);
        assert_eq!(cfg.notes.len(), 1, "知らない名前は出ない: {:?}", cfg.notes);
        let _ = std::fs::remove_file(&f);
    }
}
