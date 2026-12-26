//! 一連の流れを回す本体（主スレッドで回す。窓・音の出口・声の作り手・聞き取りのスレッドをつなぐ）。
//!
//! 1 回の流れ: マイクで話し終えを見つける → 聞き取り（別のスレッド）→ 返事（LLM。別のスレッド）→ 声の作り手 →
//! 届いた分から鳴らす → 口 → 窓。決めた文（`Input`）を渡す確かめ用の回し方もある。
//! 音声はメモリの中だけで扱い、ファイルに書かない。
//!
//! `Config::live` があると、決めた入力を回し終えた後もマイクで待ち続ける（常駐）。聞き取り・返事・声の間はマイクを止める
//! （自分の声を聞かないため。回り込みの消し込みは無い）。
//!
//! 割り込み（話している間に話しかけられたら声を止めて聞く。barge-in）は既定では持たない。話し始めたら最後まで話し、
//! 声を出し終えて `gap_ms`（live は 700 ms）たってからマイクを戻して次の聞き取りに進む。止めていた間に届いた音は捨てる
//! （戻したときに続きとして聞かない）。オーナーの指示 2026-11-04 00:37 JST「最後まで喋ってから次に進むようにしてくれていい」。
//!
//! r54: `LiveCfg::barge_in`（`--barge-in`、既定オフ）があるときだけ、マイクの回の声の出始めから少したったらマイクを開け、
//! 強い声の話し始めが来たら声を止めて、そのまま待ち（`Phase::Waiting`）に移って続きを聞く（`crate::barge`）。無ければ上のとおり。

use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use crate::audio_out::StreamPlayback;
use crate::reply::fixed_reply;
#[cfg(feature = "live2d")]
use desk_companion_l2d::ambient::Ambient;
#[cfg(feature = "live2d")]
use desk_companion_l2d::emotion;
#[cfg(feature = "live2d")]
use desk_companion_l2d::gesture::Gestures;
#[cfg(feature = "live2d")]
use desk_companion_l2d::model::L2dModel;
#[cfg(feature = "live2d")]
use desk_companion_l2d::panel::{apply, read_keys, title, Panel, KEY_HELP};
#[cfg(feature = "live2d")]
use desk_companion_l2d::params::{from_state_with, Profile, Smoother};
#[cfg(feature = "live2d")]
use desk_companion_l2d::raster::{Canvas, Plate};
#[cfg(feature = "live2d")]
use desk_companion_l2d::react::Reactor;
#[cfg(feature = "live2d")]
use desk_companion_l2d::rest::{LunaRest, LunaRestState, RestCtx, RestEvent, RestPose};
use desk_companion_proto::conductor::Conductor;
use desk_companion_proto::look::{Emotion, EyeFlash, Framing, Hand, ReactionKind};
use desk_companion_proto::machine::{Command, Timing as MachineTiming};
use desk_companion_proto::state::{DisplayState, Expression};
#[cfg(feature = "live2d")]
use minifb::{Key, Window, WindowOptions};

use crate::listen::{EndpointConfig, EndpointEvent, LiveMic};
use crate::llm::ReplyWorker;
use crate::mood;
use crate::rec::{RecEvent, RecWorker};
use crate::streamlip::StreamLip;
use crate::timing::{summarize, Breakdown, Latency, Mark, Timing};
use crate::voice::VoiceSource;

#[cfg(not(feature = "live2d"))]
#[derive(Default)]
pub(super) struct Ambient;

#[cfg(not(feature = "live2d"))]
impl Ambient {
    fn with_seed(_: u64) -> Self {
        Self
    }
    pub(super) fn nod(&mut self) {}
}

mod config;
mod ext_say;
mod fillers;
mod gap;
mod listening;
mod logger;
mod look;
mod notices;
mod pomo;
mod prompt;
mod quick;
mod script_run;
mod shiori;
mod speaking;
mod story_prep;
mod story_run;
mod recognizing;
mod thinking;
mod turn;
mod waiting;
mod warm;
mod web;
mod window;

pub use config::*;
use ext_say::{ext_prepare, ext_take};
pub use fillers::*;
pub use listening::*;
pub use logger::*;
use look::{fixed_look, look_setup, SleepyClock};
#[cfg(feature = "live2d")]
use look::unix_now_s;
pub use notices::*;
use pomo::{
    med_take_cue, med_tick, med_voice, pomo_cue_look, pomo_intent_look, pomo_status, pomo_take_cue,
    pomo_tick, pomo_voice, sched_voice, timer_take_cue, timer_tick, timer_voice,
};
#[cfg(feature = "live2d")]
use pomo::{pomo_view, timer_view};
pub use prompt::*;
use quick::{poll_music, quick_voice, take_own_cue, CueFrom};
use script_run::script_say;
use shiori::shiori_tick;
pub use story_prep::*;
use story_run::{story_start, story_stop, story_style, story_want, StoryLook};
pub use turn::*;
use warm::KeepWarm;
pub use web::*;
pub use window::*;

pub fn run(
    mut cfg: Config,
    voice: &mut dyn VoiceSource,
    rec: Option<&RecWorker>,
    llm: Option<&ReplyWorker>,
    t0: Instant,
    log: &mut Logger,
) -> Vec<RunResult> {
    let now_ms = || t0.elapsed().as_millis() as u64;
    // Discord のチャットの回は声を作らない（返事は文字で返す）。チャットの回でなければ、そのまま渡す
    let mut chat_mute = crate::discord_audio::ChatMute::new(voice);
    let voice: &mut dyn VoiceSource = &mut chat_mute;
    // r167: 既定では起動時に音の出口を開かない（一部のスピーカーは開いたときに機械音を出す）。
    // `--startup-test-tone` のときだけ今までどおり起動時に開く。
    let mut out = OutSlot::new(cfg.out_buffer_frames, cfg.audio_null);
    if cfg.startup_test_tone {
        log.line("起動のときの出口の確かめ（--startup-test-tone）: 音の出口を起動時に開く".into());
        if let Err(e) = out.open_now(log) {
            log.line(format!("音の出口を開けない: {e}"));
            return Vec::new();
        }
    } else {
        log.line("起動のときの出口の確かめはしない（既定オフ。要るときは --startup-test-tone）。音の出口は最初の声のときに開く".into());
    }
    log.line(format!("声の作り手: {}", voice.name()));
    if let Some(r) = cfg.gap_stretch {
        log.line(format!(
            "文の間を延ばす（r141）: 次の文の声がまだ届かず間が空きそうなとき、今の文の終わり（最後の {} ms まで）を声の高さを変えずに {r:.2} 倍の速さに延ばす（1 文 {} ms・1 回の返事で {} 回まで。最後の文・次が届いている文は延ばさない）",
            crate::gap_stretch::TAIL_MAX_MS,
            crate::gap_stretch::MAX_EXTRA_MS,
            crate::gap_stretch::MAX_PER_TURN
        ));
    }
    if let Some(r) = rec {
        log.line(format!("聞き取り: {}", r.name));
    }
    let mut mic_retry_at = 0u64;
    // r18: 作業の結果の知らせ
    // r20: 話している知らせ（名前と要約値。まとめなら複数）と、まとめか
    let mut notice: Option<Vec<(String, String)>> = None;
    let mut notice_digest = false;
    let mut last_talk_end = 0u64;
    let mut last_voice_warm: Option<u64> = None;
    // r36: 話しているイベントと、最後のやり取りの時刻（ext の時計の UNIX 秒）
    let mut ext_now: Option<crate::ext::ExtEvent> = None;
    // r109: 朝の一言の後ろに足す、まとめの話題の文（朝の一言を話すと決めたときだけ）
    let mut digest_tail: Option<String> = None;
    let mut dg_tail: Option<String> = None;
    let mut ext_last_talk: Option<i64> = None;
    let mut ext_seen_talk_end = 0u64;
    // r55: ラジオの一言を話している（窓の題に ON AIR を出す）
    let mut radio_now = false;
    // r155: 夜のふりかえりを話している
    let mut evening_now = false;
    // r107: ポモドーロの一言を話している（r144: 声のタイマーの一言も。記録に書く名前）
    let mut pomo_now: Option<&'static str> = None;
    if let Some(p) = cfg.live.as_ref().and_then(|l| l.pomodoro.as_ref()) {
        log.line(format!("ポモドーロ（r107）: {}", p.describe()));
    }
    if let Some(v) = cfg.live.as_ref().and_then(|l| l.timer.as_ref()) {
        log.line(format!("声のタイマー（r144）: {}", v.describe()));
    }
    if let Some(m) = cfg.live.as_ref().and_then(|l| l.medicine.as_ref()) {
        log.line(format!("お薬: {}", m.describe()));
    }
    // r97: 今の 1 回がおやすみモードの声か
    let mut story_now = false;
    // r159: 今の 1 回が台本の読み上げの声（区切りか決めた一言）か。頁の頼みで今の声を止めたか（黙らせるキーと分ける）
    let mut script_now = false;
    let mut script_cmd_cut = false;
    let story_look: StoryLook = cfg
        .live
        .as_ref()
        .and_then(|l| l.story.as_ref())
        .map(|s| (s.cfg.prefix.clone(), s.cfg.caption.clone(), s.cfg.volume));
    let mut prep: Option<Prep> = None;
    if let Some(s) = cfg.live.as_ref().and_then(|l| l.story.as_ref()) {
        log.line(format!("おやすみモード（r97）: {}", s.describe()));
        if cfg.live.as_ref().is_some_and(|l| l.ext.is_none()) {
            log.line("おやすみモード（r97）: 外のイベントの入口（--ext-events）が無いので、暗さが分からず始まらない".into());
        }
    }
    // r20: 黙らせるキーで止めた（考え中の返事は捨てる・作りかけの声は鳴らさずに受け流す）
    let mut cut_now = false;
    let mut draining: Option<u64> = None;
    // r54: 割り込みのために話している間マイクを開けている。割り込みで止めたときの「どこまで話したか」（最後の数文字）
    let mut barge_listen = false;
    let mut barge_tail: Option<String> = None;
    // r78: 先回りで頼んだ文と頼んだ時刻（now_ms）。捨てると決めた返事の数（届いたら話さずに捨てる。返事は頼んだ順に届く）
    let mut spec: Option<(String, u64)> = None;
    let mut stale_replies = 0usize;
    // r79: 音量を下げた時刻・相づちかを決める聞き取りを待っている発話
    let mut duck: Option<u64> = None;
    let mut bc_wait: Option<desk_companion_proto::audio::AudioBuffer> = None;
    // r135（r80 を置き換え）: 聞いている間のあいづち。鳴らしている音、今の話しかけの最初の下見の番号と、
    // その話しかけの下見の文に呼びかけがあったか（窓の外でも、呼びかけのある話なら言ってよい）
    let mut listen_bc_play: Option<crate::audio_out::Playback> = None;
    let mut bc_first_seq: Option<u64> = None;
    let mut bc_wake = false;
    // r83: 調べもの。使うつもりの調べもの（番号・言葉）と、それが下見で始めたものか。届いた結果（まだ頼んでいない）と、
    // まとめを LLM に頼んだ結果（返事を待っている。頼んだ時刻）
    let mut dg_want: Option<(u64, String)> = None;
    let mut dg_from_probe = false;
    let mut dg_ready: Option<crate::delegate::Found> = None;
    let mut dg_asked: Option<(crate::delegate::Found, u64)> = None;
    // r59: 「今のは忘れて」を聞き返して答えを待っている（期限 ms）
    let mut forget_ask: Option<u64> = None;
    // r99: 窓の中で持っておいた切れ端（文, 時刻）。`--hold-fragments` のときだけ
    let mut held_frag: Option<(String, u64)> = None;
    let hold_frag_on = cfg.live.as_ref().is_some_and(|l| l.hold_fragments);
    // r100: この会話の前のやり取り（相手の文, 返事, 時刻）
    let hist_n = cfg.live.as_ref().map_or(0, |l| l.llm_history);
    let mut conv_hist = ConvHistory::default();
    let mut notice_sounds = 0usize;
    let mut sim_keys: Vec<(crate::notice::GateKey, Option<i64>, usize)> = Vec::new();
    if let Some(l) = cfg.live.as_ref() {
        let (off, base) = l
            .inbox
            .as_ref()
            .map(|ic| (ic.clock.offset_s, ic.clock.now()))
            .unwrap_or((0, 0));
        for (k, at) in &l.sim_keys {
            sim_keys.push(match at {
                crate::notice::SimAt::Clock(sod) => {
                    (*k, Some(crate::notice::next_sod_at(base, off, *sod)), 0)
                }
                crate::notice::SimAt::NoticeSound(n) => (*k, None, *n),
            });
        }
    }
    if let Some(l) = cfg.live.as_mut() {
        if let Some(m) = l.mic.as_mut() {
            m.set_muted(true);
        }
        log.line(format!(
            "マイク（常駐）: {}、{}",
            l.mic
                .as_ref()
                .map(|m| m.describe.clone())
                .unwrap_or_else(|| "まだ無い（つながるまで 3 秒ごとに探す）".into()),
            l.max_turns
                .map(|n| format!("{n} 回答えたら終わる"))
                .unwrap_or_else(|| "窓を閉じるまで".into())
        ));
        if l.mic_reopen {
            log.line(
                "マイクの開き直し（r132）: 流れが止まったら既定の入力を開き直す（--no-mic-reopen で外す）"
                    .into(),
            );
        }
    }
    log.line(format!(
        "返事を考える: {}",
        llm.map(|l| l.name.clone())
            .unwrap_or_else(|| "固定の返事（r3 から）".into())
    ));

    // 窓（任意・--features live2d 時のみ描画）
    #[cfg(feature = "live2d")]
    let ambient_on = cfg.window.as_ref().is_some_and(|w| w.ambient);
    #[cfg(feature = "live2d")]
    let mouth_level_on = cfg.window.as_ref().is_some_and(|w| w.mouth_voice_level);
    #[cfg(feature = "live2d")]
    let mut mouth_level = crate::mouthlevel::VoiceLevel::default();
    #[cfg(feature = "live2d")]
    let mut smoother = Smoother::default();
    // ゆらぎ（話すときの感情は turn.feeling）
    let ambient_seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut ambient = Ambient::with_seed(ambient_seed);
    #[cfg(feature = "live2d")]
    let mut reactor = Reactor::with_seed(ambient_seed);
    #[cfg(feature = "live2d")]
    let mut luna_rest = LunaRest::with_seed(ambient_seed ^ 0x4c55_4e41);
    #[cfg(feature = "live2d")]
    let mut rest_pose = RestPose::default();
    #[cfg(feature = "live2d")]
    let mut ambient_light = crate::backdrop::AmbientLight::default();
    #[cfg(feature = "live2d")]
    let mut last_life_day: Option<i64> = None;
    #[cfg(feature = "live2d")]
    let mut was_thinking = false;
    #[cfg(feature = "live2d")]
    let mut last_think_pose = None;
    #[cfg_attr(not(feature = "live2d"), allow(unused_mut))]
    let mut win = cfg.window.as_ref().and_then(|w| open_window(w, log));
    #[cfg(feature = "live2d")]
    let mut last_blink_interval_ms = MachineTiming::default().blink_interval_ms();
    #[cfg_attr(not(feature = "live2d"), allow(unused_mut, unused_variables))]
    let (mut backdrop, sleepy) = look_setup(
        win.as_ref(),
        cfg.window.as_ref().and_then(|w| w.background.as_ref()),
        cfg.sleepy_hours,
        log,
    );
    // 仕草（目・手）。手の動きは待機の動きと同じ置き場から読む
    #[cfg(feature = "live2d")]
    let mut gestures = Gestures::default();
    #[cfg(feature = "live2d")]
    let mut last_hand = Hand::Rest;
    #[cfg(feature = "live2d")]
    let mut last_tease = None;
    #[cfg(feature = "live2d")]
    if let (true, Some(dir)) = (
        ambient_on && win.is_some(),
        cfg.window
            .as_ref()
            .and_then(|w| w.idle.as_deref())
            .and_then(|p| p.parent()),
    ) {
        let (g, n) = Gestures::load(dir);
        gestures = g;
        log.line(format!(
            "仕草: 照れ・困ったの返事の始めに目を切り替える、手の動き {n} 組（説明は人差し指、ポモドーロを始めるときは胸に手、しばらく話しかけられないときと休憩中は {} 秒ごとに猫じゃらし）",
            desk_companion_l2d::gesture::FOXTAIL_EVERY_S
        ));
    }

    let mut c = Conductor::new(MachineTiming::default());
    let start = now_ms();
    let _ = c.command(Command::Show, start);
    let mut phase = Phase::Gap { until: start + 800 };
    let mut idx = 0usize;
    let mut results = Vec::new();
    // r133: 区間ごとの遅れ（直近 512 件。p50・p95 はまとめを出すときだけ数える）
    let mut latency = Latency::default();
    // r18・r20: 知らせを見に行く時刻・読んだ印の片付けの時刻・後に回している理由
    let mut inbox_sched = InboxSched::default();
    // r49: 1 回のやり取りごとに初めに戻す値（Turn）
    let mut turn = Turn::default();
    let mut pb: Option<StreamPlayback> = None;
    let mut lip = StreamLip::with_config(cfg.vowel);
    let mut voice_rate = 0u32;
    let mut last_lip_rebuild = 0u64;
    // r22: 次の区切りの見積もり（回をまたいで持つ）
    let mut guess = NextGuess::default();
    // r19: 待ちに入った回数（確かめ用のボタンに使う）と、窓のボタン（スペースキー・クリック）
    let mut waits = 0usize;
    #[cfg(feature = "live2d")]
    let mut button = crate::wake::ButtonEdge::default();
    #[cfg(feature = "live2d")]
    let mut pointer = crate::touch::Pointer::default();
    let mut touch_due: Option<crate::touch::Reaction> = None;
    let mut watch_due: Option<String> = None;
    let mut last_dg: Option<(String, String, u64)> = None;
    // r18: 出口へ渡した声（turn.sent）の周波数
    let mut sent_rate = 0u32;
    // r26: 考え始めた時刻（--llm-stream の最初の区切りの記録用）
    let mut think_from = 0u64;
    let mut reply = String::new();
    // Discord のチャットの文を、聞き取りの結果として 1 度だけ渡す
    let mut chat_ev: Option<RecEvent> = None;
    // r46: 直前の発話の声の部分の長さ（ms）と強さ（dBFS）。数値だけ
    let mut last_voice: Option<(u64, f32)> = None;
    let mut last_state: Option<DisplayState> = None;
    #[cfg(feature = "live2d")]
    let mut last_frame = now_ms();
    #[cfg(feature = "live2d")]
    let (mut frames, mut render_sum) = (0u64, 0u128);
    #[cfg(feature = "live2d")]
    let mut sway_sum = 0f64;
    // r11: 窓の左上の板・キー・窓の題（声の作り手の様子と直近の誤りも出す）
    #[cfg(feature = "live2d")]
    let mut panel = Panel::default();
    let mut last_title = 0u64;
    #[cfg(feature = "live2d")]
    let mut last_web_status = 0u64;
    #[cfg(feature = "live2d")]
    let mut last_web_reply = String::new();
    #[cfg(feature = "live2d")]
    let mut web_reply_seq = 0u64;
    #[cfg(feature = "live2d")]
    let (fps_full, fps_calm) = cfg
        .window
        .as_ref()
        .map_or((DEFAULT_WINDOW_FPS, 0), |w| (w.fps, w.idle_fps));
    #[cfg(feature = "live2d")]
    let mut fps_now = fps_full;
    #[cfg(feature = "live2d")]
    let (threads_full, threads_calm) = cfg.window.as_ref().map_or(
        (DEFAULT_WINDOW_THREADS, DEFAULT_WINDOW_IDLE_THREADS),
        |w| (w.threads, w.idle_threads),
    );
    #[cfg(feature = "live2d")]
    let mut threads_now = 0usize;
    let mut mem_page: Option<crate::memory::page::Remote> = None;
    #[cfg_attr(not(feature = "live2d"), allow(unused_variables, unused_assignments))]
    let mut has_web_stories = false;
    #[cfg_attr(not(feature = "live2d"), allow(unused_mut))]
    let mut web = cfg
        .window
        .as_ref()
        .filter(|_| win.is_some())
        .and_then(|w| w.web.as_ref())
        .and_then(|c| {
            // r113: おやすみモードの置き場があれば、台本を置く頁も出す
            // r159: 読み上げ（--script-read）のときは、その置き場（既定はおやすみモードと同じ）を出す
            let script = cfg.script_read.as_ref().map(|s| s.remote());
            let stories = script.as_ref().map(|r| r.dir().to_path_buf()).or_else(|| {
                cfg.live
                    .as_ref()
                    .and_then(|l| l.story.as_ref())
                    .and_then(|s| s.dir())
                    .map(PathBuf::from)
            });
            has_web_stories = stories.is_some();
            let memory = match (c.memory, cfg.memory.is_some(), c.token_file.as_deref()) {
                (false, ..) => None,
                (true, false, _) => {
                    log.line("記憶と日記の頁: --web-view-memory は記憶（--memory-dir と --memory-daily）があるときだけ".into());
                    None
                }
                (true, true, Some(t)) if t.as_os_str() == "off" => {
                    log.line("記憶と日記の頁: --web-view-token off では出さない（合言葉が要る）".into());
                    None
                }
                _ => Some(crate::memory::page::Remote::new()),
            };
            mem_page = memory.clone();
            start_web(c, stories, script, memory, log)
        });
    if let (Some(v), true) = (
        web.as_ref(),
        cfg.live.as_ref().is_some_and(|l| l.touch.is_some()),
    ) {
        v.set_touch(true);
        log.line("なでる・つつく: iPad の頁でも、頭をなでる・続けてつつくと返す".into());
    }
    let web_story_audio = web.is_some()
        && cfg
            .window
            .as_ref()
            .and_then(|w| w.web.as_ref())
            .is_some_and(|c| c.story_audio);
    let web_all_audio = web.is_some()
        && cfg
            .window
            .as_ref()
            .and_then(|w| w.web.as_ref())
            .is_some_and(|c| c.all_audio);
    if web_all_audio {
        log.line("3D フロントエンド向け声配信: /audio に聞き手がつながっている間は全ての声を流す（--web-view-all-audio）".to_string());
    } else if web_story_audio {
        log.line("おやすみモードの声（r104）: 頁で「音を iPad で鳴らす」を押した iPad があれば、そちらから鳴らす（Mac は無音）".to_string());
    }
    // r95: 2 枚目の画面を見る（2 秒ごと）。移す前の位置を覚えておき、消えたら戻す
    #[cfg(feature = "live2d")]
    let mut follow: Option<FollowState> =
        cfg.window
            .as_ref()
            .filter(|w| w.look.follow_extra)
            .map(|_| {
                (
                    crate::screens::Follow::default(),
                    0u64,
                    None::<(isize, isize)>,
                )
            });
    let mut last_error: Option<(String, u64)> = None;
    #[cfg(feature = "live2d")]
    if win.is_some() {
        log.line(format!("窓のキー: {KEY_HELP}"));
        log.line(
            "窓のキー（r20）: F 集中中の切り替え（知らせを話さない／話す）、M 黙らせる（今の声を止め、決めた時刻まで知らせを話さない。もう一度 M で戻す）、スペース・クリック 次の 1 回は呼びかけなしで聞く。窓が前にあるときだけ効く"
                .into(),
        );
        if cfg.live.as_ref().is_some_and(|l| l.pomodoro.is_some()) {
            log.line("窓のキー（r107）: ポモドーロが使えるので（既定。--no-pomodoro で外す）、F はポモドーロを始める／止める（作業の間は集中中と同じく知らせを話さない）".into());
        }
    }

    let mut warm = KeepWarm::new(now_ms(), cfg.llm_keep_warm_s);
    loop {
        let now = now_ms();
        poll_music(cfg.live.as_mut(), &phase, log);
        // r132: マイクの流れが止まっていたら、既定の入力を開き直す（WAV の入力と --no-mic-reopen では何もしない）
        if let Some(l) = cfg.live.as_mut().filter(|l| l.mic_reopen) {
            if let Some(m) = l.mic.as_mut() {
                for n in m.maintain() {
                    log.line(n);
                }
            }
        }
        // r54: 割り込みのために開けたマイクは、割り込まずに話し終えた（止めた）ら閉じる（gap の間は従来どおり止めたまま）
        if barge_listen && !matches!(phase, Phase::Speaking) {
            barge_listen = false;
            if let Some(m) = cfg.live.as_mut().and_then(|l| l.mic.as_mut()) {
                m.set_muted(true);
            }
        }
        // r159: iPad の頁の読み上げの頼みを受け取る（名前だけ。ファイルはここで読む）
        if let Some(sr) = cfg.script_read.as_mut() {
            let p = sr.poll(now);
            p.notes.into_iter().for_each(|n| log.line(n));
            if p.started {
                // 自分で選んだ読み上げが先。おやすみモードは止める（話している・考えている途中なら声ごと）
                if story_now && matches!(phase, Phase::Thinking | Phase::Speaking) {
                    cut_now = true;
                } else if let Some(st) = cfg
                    .live
                    .as_mut()
                    .and_then(|l| l.story.as_mut())
                    .filter(|s| s.active())
                {
                    log.line(st.stop("台本の読み上げを始めた"));
                }
            }
            if p.cut && script_now && matches!(phase, Phase::Speaking) {
                cut_now = true;
                script_cmd_cut = true;
            }
        }
        let script_busy = cfg.script_read.as_ref().is_some_and(|s| s.active());
        if let (Some(r), Some(m)) = (mem_page.as_ref(), cfg.memory.as_mut()) {
            for (id, ask) in r.take() {
                let mut notes = Vec::new();
                let (out, forgot) = m.page(&ask, &mut notes);
                notes.into_iter().for_each(|n| log.line(n));
                if let Some((h, rp)) = forgot {
                    conv_hist.forget_pair(&h, &rp);
                }
                r.answer(id, out);
            }
        }
        // r155: 夜のふりかえりがバックグラウンドで LLM を使っているか（記憶の要約と競合させない）
        let evening_gen = cfg
            .live
            .as_ref()
            .and_then(|l| l.evening.as_ref())
            .is_some_and(crate::evening::EveningRecap::is_generating);
        // r48: 記憶の見回り（日替わり・要約の頼み。頼みは待っている間だけ始める）
        if let Some(m) = cfg.memory.as_mut() {
            // r63: 話しかけの途中（声が始まった）は待っていないとみなす（新しい要約の頼みを始めない）
            let talking = cfg
                .live
                .as_ref()
                .and_then(|l| l.mic.as_ref())
                .is_some_and(|m| m.in_speech());
            let idle = (matches!(phase, Phase::Waiting) && !talking)
                || (matches!(phase, Phase::Gap { .. }) && !results.is_empty());
            // r63: 返事を考えている・話しながら続きを受け取っている間は LLM の枠が要る（要約の頼みをやめさせる）
            let need_llm = matches!(phase, Phase::Thinking | Phase::Speaking)
                || spec.is_some()
                || dg_asked.is_some()
                || evening_gen;
            let mut notes = Vec::new();
            m.tick_with(idle, need_llm, &mut notes);
            notes.into_iter().for_each(|n| log.line(n));
            // r102: 頭の中（dreaming が書いた・オーナーが書き換えた）が変わったら、返事の作り手に渡す。待っている間なら温め直す
            // （system が変わるので、次の返事は頼み全体を計算し直す。温めておけば、その次からはまた使い回せる）
            if let (Some(w), Some(h)) = (llm, m.take_head()) {
                let n = h.as_ref().map_or(0, |x| x.chars().count());
                w.set_head(h);
                log.line(format!(
                    "記憶: 頭の中を返事の頼みの system に入れた（{n} 字）{}",
                    if idle && w.warm() {
                        "。温め直しを頼んだ（鳴らさない）"
                    } else {
                        ""
                    }
                ));
            }
            // r64: 要約の頼みの後、待っている間に返事の頼みを 1 度温め直す（しないと次の返事が 1〜2 秒遅れる。docs/records/history.md §70）
            if idle {
                if let Some(w) = llm.filter(|_| m.take_rewarm()) {
                    if w.warm() {
                        log.line(
                            "記憶: 要約の後なので返事の頼みの温め直しを頼んだ（鳴らさない）".into(),
                        );
                    }
                }
            }
        }
        // r105・r115: 待っている間だけ、決めた間隔で LLM の重みと声の作り手を温める（何か話したら数え直す。おやすみモードの間はしない）
        // 呼びかけ待ち中の生活音による短い Recognizing でカウントを巻き戻さない
        let wake_engaged_now = voice_engaged(
            cfg.live.as_ref().is_some_and(|l| l.wake.on),
            cfg.live.as_ref().is_some_and(|l| l.wake.is_open()),
        );
        let idle = is_passive_wait(&phase, wake_engaged_now) && !story_now && !script_busy;
        warm.tick(
            now,
            idle,
            // r143: 前のやり取りが切れていたら（10 分話さない）先に渡す。作り手は次の返事の頭を読み込ませ直す
            |n| {
                send_history(llm, &conv_hist, hist_n > 0, now);
                llm.is_some_and(|w| w.keep_warm(n))
            },
            || {
                let ok = voice.warm();
                if ok {
                    last_voice_warm = Some(now);
                }
                ok
            },
        )
        .into_iter()
        .for_each(|n| log.line(n));
        // r107: ポモドーロの時刻を進める（区切りの一言は待っている間に話す）
        pomo_tick(cfg.live.as_mut(), cfg.memory.as_mut(), log);
        timer_tick(cfg.live.as_mut(), log);
        // 夜のお薬（席に着いた・戻ってきたことは、前の回に外のイベントで受け取った分を渡す）
        med_tick(cfg.live.as_mut(), log);
        // r36: 外からのイベントを受け取り、待ち行列に入れる（忙しい間は期限切れを捨てるだけ）
        let evening_busy = !matches!(phase, Phase::Waiting)
            || spec.is_some()
            || dg_asked.is_some()
            || story_now
            || script_busy
            || cfg
                .live
                .as_ref()
                .and_then(|l| l.mic.as_ref())
                .is_some_and(|m| m.in_speech());
        if let Some(l) = cfg.live.as_mut() {
            if let Some(x) = l.ext.as_mut() {
                x.intake(
                    last_talk_end,
                    &mut ext_seen_talk_end,
                    &mut ext_last_talk,
                    l.radio.as_mut(),
                    l.evening.as_mut(),
                    cfg.mailcal.as_mut(),
                    log,
                );
            }
            // r155: 夜のふりかえりの状態更新（見送り・会話割り込み停止・生成結果の回収）
            evening_tick(l, evening_busy, log);
        }
        shiori_tick(
            cfg.live.as_mut(),
            cfg.memory.as_ref(),
            voice,
            evening_busy,
            log,
        );
        // r85: 天気予報を裏で取り直す（r86: 起動時と 5・11・17 時の発表の後）。記録には字数だけ
        if let Some(w) = cfg.weather.as_mut() {
            if let Some(n) = w.tick(now_ms()) {
                log.line(n);
            }
        }
        // r83: 調べものの結果を受け取る（どの段でも）。使うつもりの番号なら残し、LLM が空いていればすぐまとめを頼む
        // （「ちょっと調べてみるね」を話している間にまとめが出来上がる）。ほかの番号は捨てる
        if let Some(d) = cfg.live.as_mut().and_then(|l| l.delegate.as_mut()) {
            while let Some(f) = d.try_found() {
                if dg_want.as_ref().is_some_and(|(id, _)| *id == f.id) {
                    dg_want = None;
                    log.line(format!(
                        "調べものの結果が届いた（{}、結果 {} 字、{} ms{}）",
                        log.said(&f.query),
                        f.result.chars().count(),
                        f.ms,
                        f.note
                            .as_deref()
                            .map(|n| format!("、{n}"))
                            .unwrap_or_default()
                    ));
                    dg_ready = Some(f);
                } else {
                    log.line(format!(
                        "使わなくなった調べものの結果を捨てた（{} ms）",
                        f.ms
                    ));
                }
            }
        }
        if dg_asked.is_none()
            && spec.is_none()
            && matches!(phase, Phase::Speaking | Phase::Gap { .. } | Phase::Waiting)
        {
            if let (Some(f), Some(l)) = (dg_ready.as_ref(), llm) {
                if !f.result.is_empty()
                    && l.submit_with_memory(&crate::delegate::prompt_for(f), None)
                {
                    log.line("調べもの: 結果のまとめを先に頼んだ（待ちに戻ったらすぐ話す）".into());
                    dg_asked = dg_ready.take().map(|f| (f, now_ms()));
                }
            }
        }
        // r20: 黙らせるキーで止めた声の残りは、鳴らさずに受け取って捨てる（次の声に混ざらないように。メモリの中だけ）
        if let (Some(since), false) = (draining, matches!(phase, Phase::Speaking)) {
            let ch = voice.poll();
            if ch.done || now > since + 30_000 {
                draining = None;
                log.line("止めた声の残りを受け流し終えた".into());
            }
        }
        // r20: 確かめ用の窓のキー（時刻か、何回目かの知らせの声の出始め）
        if !sim_keys.is_empty() {
            let t = cfg
                .live
                .as_ref()
                .and_then(|l| l.inbox.as_ref())
                .map(|ic| ic.clock.now());
            let mut fire = Vec::new();
            sim_keys.retain(|(k, at, n)| {
                let due = match at {
                    Some(a) => t.is_some_and(|t| t >= *a),
                    None => *n > 0 && notice_sounds >= *n,
                };
                if due {
                    fire.push(*k);
                }
                !due
            });
            for k in fire {
                let busy = matches!(phase, Phase::Speaking | Phase::Thinking);
                if let Some(l) = cfg.live.as_mut() {
                    log.line(format!(
                        "（確かめ用に押したことにした）{}",
                        gate_key(k, l, busy, &mut cut_now)
                    ));
                }
            }
        }
        match &mut phase {
            Phase::Gap { until } if now >= *until && draining.is_none() => {
                let flow = gap::step(gap::GapStep {
                    cfg: &mut cfg,
                    voice: &mut *voice,
                    llm,
                    log: &mut *log,
                    t0,
                    now,
                    turns_done: results.len(),
                    phase: &mut phase,
                    idx: &mut idx,
                    barge_tail: &mut barge_tail,
                    c: &mut c,
                    duck: &mut duck,
                    bc_wait: &mut bc_wait,
                    waits: &mut waits,
                    turn: &mut turn,
                    lip: &mut lip,
                    out: &mut out,
                    pb: &mut pb,
                    reply: &mut reply,
                    script_now: &mut script_now,
                    forget_ask: &mut forget_ask,
                    conv_hist: &mut conv_hist,
                    think_from: &mut think_from,
                    last_error: &mut last_error,
                });
                if let Flow::Next = flow {
                    continue;
                }
            }
            Phase::Waiting => {
                let flow = waiting::step(waiting::Wait {
                    cfg: &mut cfg,
                    voice: &mut *voice,
                    log: &mut *log,
                    phase: &mut phase,
                    turn: &mut turn,
                    reply: &mut reply,
                    last_error: &mut last_error,
                    c: &mut c,
                    pb: &mut pb,
                    out: &mut out,
                    lip: &mut lip,
                    idx: &mut idx,
                    ambient: &mut ambient,
                    cut_now: &mut cut_now,
                    listen_bc_play: &mut listen_bc_play,
                    last_talk_end,
                    last_voice_warm: &mut last_voice_warm,
                    dg_ready: &mut dg_ready,
                    dg_asked: &mut dg_asked,
                    dg_tail: &mut dg_tail,
                    dg_want: &mut dg_want,
                    dg_from_probe: &mut dg_from_probe,
                    pomo_now: &mut pomo_now,
                    digest_tail: &mut digest_tail,
                    bc_wake: &mut bc_wake,
                    bc_first_seq: &mut bc_first_seq,
                    bc_wait: &mut bc_wait,
                    think_from: &mut think_from,
                    spec: &mut spec,
                    mic_retry_at: &mut mic_retry_at,
                    last_title: &mut last_title,
                    ext_now: &mut ext_now,
                    conv_hist: &mut conv_hist,
                    story_now: &mut story_now,
                    script_now: &mut script_now,
                    radio_now: &mut radio_now,
                    prep: &mut prep,
                    notice_digest: &mut notice_digest,
                    notice: &mut notice,
                    last_voice: &mut last_voice,
                    inbox_sched: &mut inbox_sched,
                    evening_now: &mut evening_now,
                    chat_ev: &mut chat_ev,
                    barge_tail: &mut barge_tail,
                    rec,
                    llm,
                    t0,
                    now,
                    hist_n,
                    story_look: &story_look,
                    sleepy: &sleepy,
                    script_busy,
                    draining,
                    touch_due: &mut touch_due,
                    watch_due: &mut watch_due,
                    last_dg: &mut last_dg,
                });
                if let Flow::Next = flow {
                    continue;
                }
            }
            // r54: 割り込みで止めた声の残りを受け流し終えるまで、聞き取りの結果は待たせる（従来は残りがあるときここに来ない）
            Phase::Recognizing if draining.is_none() => {
                let flow = recognizing::step(recognizing::Recog {
                    cfg: &mut cfg,
                    voice: &mut *voice,
                    log: &mut *log,
                    phase: &mut phase,
                    turn: &mut turn,
                    reply: &mut reply,
                    last_error: &mut last_error,
                    c: &mut c,
                    pb: &mut pb,
                    idx: &mut idx,
                    ambient: &mut ambient,
                    stale_replies: &mut stale_replies,
                    last_voice,
                    dg_want: &mut dg_want,
                    dg_ready: &mut dg_ready,
                    dg_from_probe: &mut dg_from_probe,
                    dg_asked: &mut dg_asked,
                    dg_tail: &mut dg_tail,
                    conv_hist: &mut conv_hist,
                    held_frag: &mut held_frag,
                    chat_ev: &mut chat_ev,
                    spec: &mut spec,
                    script_now: &mut script_now,
                    story_now: &mut story_now,
                    forget_ask: &mut forget_ask,
                    lip: &mut lip,
                    last_lip_rebuild: &mut last_lip_rebuild,
                    think_from: &mut think_from,
                    barge_tail: &mut barge_tail,
                    rec,
                    llm,
                    t0,
                    now,
                    hist_n,
                    story_look: &story_look,
                    sleepy: &sleepy,
                    last_dg: &last_dg,
                });
                if let Flow::Next = flow {
                    continue;
                }
            }
            Phase::Thinking => {
                let flow = thinking::step(thinking::Think {
                    cfg: &mut cfg,
                    voice: &mut *voice,
                    llm,
                    log: &mut *log,
                    t0,
                    now,
                    think_from,
                    hist_n,
                    story_look: &story_look,
                    phase: &mut phase,
                    turn: &mut turn,
                    notice: &mut notice,
                    ext_now: &mut ext_now,
                    digest_tail: &mut digest_tail,
                    dg_tail: &mut dg_tail,
                    story_now: &mut story_now,
                    cut_now: &mut cut_now,
                    stale_replies: &mut stale_replies,
                    conv_hist: &mut conv_hist,
                    c: &mut c,
                    idx: &mut idx,
                    pb: &mut pb,
                    lip: &mut lip,
                    last_lip_rebuild: &mut last_lip_rebuild,
                    reply: &mut reply,
                    last_error: &mut last_error,
                    last_talk_end: &mut last_talk_end,
                });
                if let Flow::Next = flow {
                    continue;
                }
            }
            Phase::Speaking => {
                let flow = speaking::step(speaking::Speak {
                    cfg: &mut cfg,
                    voice: &mut *voice,
                    log: &mut *log,
                    phase: &mut phase,
                    turn: &mut turn,
                    lip: &mut lip,
                    pb: &mut pb,
                    last_talk_end: &mut last_talk_end,
                    reply: &mut reply,
                    c: &mut c,
                    idx: &mut idx,
                    sent_rate: &mut sent_rate,
                    story_now: &mut story_now,
                    script_now: &mut script_now,
                    notice: &mut notice,
                    guess: &mut guess,
                    duck: &mut duck,
                    bc_wait: &mut bc_wait,
                    latency: &mut latency,
                    last_title: &mut last_title,
                    last_lip_rebuild: &mut last_lip_rebuild,
                    ext_now: &mut ext_now,
                    pomo_now: &mut pomo_now,
                    out: &mut out,
                    notice_digest: &mut notice_digest,
                    evening_now: &mut evening_now,
                    conv_hist: &mut conv_hist,
                    barge_listen: &mut barge_listen,
                    voice_rate: &mut voice_rate,
                    script_cmd_cut: &mut script_cmd_cut,
                    radio_now: &mut radio_now,
                    last_error: &mut last_error,
                    draining: &mut draining,
                    cut_now: &mut cut_now,
                    results: &mut results,
                    notice_sounds: &mut notice_sounds,
                    held_frag: &mut held_frag,
                    barge_tail: &mut barge_tail,
                    rec,
                    t0,
                    now,
                    hist_n,
                    story_look: &story_look,
                    sleepy: &sleepy,
                    web_story_audio,
                    web_all_audio,
                    hold_frag_on,
                    web: &web,
                });
                if let Flow::Next = flow {
                    continue;
                }
            }
            Phase::Done => {
                if let Some(m) = cfg.memory.as_mut() {
                    let mut notes = Vec::new();
                    m.finish(&mut notes);
                    notes.into_iter().for_each(|n| log.line(n));
                }
                break;
            }
            _ => {}
        }

        // 口・まばたき・待機
        let st = match pb.as_ref() {
            // 鳴らし終えたら話を終える（声の長さの端数で位置が届かないことがあるため）
            Some(p) if c.is_speaking() => c.tick_at_position(
                now,
                if p.finished() {
                    u64::MAX / 2
                } else {
                    p.position_ms()
                },
            ),
            _ => c.tick(now),
        };
        if let Ok(st) = st {
            if last_state.map(|l| {
                l.mouth != st.mouth || l.expression != st.expression || l.blink != st.blink
            }) != Some(false)
            {
                log.line(format!(
                    "状態 口={} 表情={} まばたき={}",
                    st.mouth.label(),
                    st.expression.label(),
                    st.blink.label()
                ));
            }
            last_state = Some(st);
            #[cfg(feature = "live2d")]
            if let Some((wnd, m, canvas, buf, framing)) = win.as_mut() {
                if !wnd.is_open() || wnd.is_key_down(Key::Escape) {
                    log.line("窓が閉じられた".into());
                    break;
                }
                for k in read_keys(wnd) {
                    log.line(apply(k, m, &mut panel));
                }
                // r20: 窓のキー F（集中中の切り替え）・M（黙らせる）。窓が前にあるときだけ
                let keys = crate::notice::gate_keys(
                    wnd.is_active(),
                    wnd.is_key_pressed(Key::F, minifb::KeyRepeat::No),
                    wnd.is_key_pressed(Key::M, minifb::KeyRepeat::No),
                );
                for k in keys {
                    let busy = matches!(phase, Phase::Speaking | Phase::Thinking);
                    if let Some(l) = cfg.live.as_mut() {
                        log.line(gate_key(k, l, busy, &mut cut_now));
                    }
                }
                // r19: ボタン（窓が前にあるときのスペースキー・窓のクリック）。次の 1 回は呼びかけなしで聞く
                if !matches!(phase, Phase::Waiting) {
                    touch_due = None;
                }
                let touch_on = cfg.live.as_ref().is_some_and(|l| l.touch.is_some());
                let mouse_down = wnd.get_mouse_down(minifb::MouseButton::Left);
                let space = wnd.is_key_pressed(Key::Space, minifb::KeyRepeat::No);
                let mut touches = Vec::new();
                let pressed = if touch_on {
                    let size = wnd.get_size();
                    let pos = wnd
                        .get_mouse_pos(minifb::MouseMode::Discard)
                        .and_then(|m| crate::touch::picture_point(m, size, (canvas.width, canvas.height)));
                    let active = wnd.is_active();
                    let g = pointer.update(active && mouse_down, pos.filter(|_| active), now);
                    touches.extend(g);
                    touches.extend(web.as_ref().map(|v| v.take_touches()).unwrap_or_default());
                    button.update(active, space, false) || g == Some(crate::touch::Gesture::Tap)
                } else {
                    button.update(wnd.is_active(), space, mouse_down)
                };
                if let Some(l) = cfg.live.as_mut() {
                    let playing_now = gestures.hand() == Hand::Foxtail;
                    for g in touches {
                        let Some(r) = l
                            .touch
                            .as_mut()
                            .and_then(|t| t.on_with_context(g, now, rest_pose.state, playing_now))
                        else {
                            continue;
                        };
                        if ambient_on {
                            for ev in luna_rest.on_touch() {
                                if let RestEvent::StateChanged(s) = ev {
                                    log.line(format!("暮らし: ルナ {}", s.label()));
                                }
                            }
                        }
                        if matches!(phase, Phase::Waiting) && touch_due.is_none() {
                            touch_due = Some(r);
                        } else {
                            log.line(format!(
                                "なでる・つつく（{}）: 話している・考えている途中なので返さない",
                                r.kind.label()
                            ));
                        }
                    }
                }
                if let (true, Some(l)) = (pressed, cfg.live.as_mut()) {
                    if l.wake.on {
                        let listening = matches!(phase, Phase::Waiting);
                        l.wake.button(now, listening);
                        log.line(format!(
                            "ボタン: 次の 1 回は呼びかけなしで聞く（{}）",
                            if listening {
                                "今から窓を開けた"
                            } else {
                                "話し終えて聞き始めたら窓を開ける"
                            }
                        ));
                    }
                }
                let dt = ((now - last_frame).max(1) as f32 / 1000.0).min(0.1);
                last_frame = now;
                let waiting = matches!(phase, Phase::Waiting | Phase::Recognizing);
                let wake_on = cfg.live.as_ref().is_some_and(|l| l.wake.on);
                let wake_open_now = cfg.live.as_ref().is_some_and(|l| l.wake.is_open());
                let engaged_voice = voice_engaged(wake_on, wake_open_now);
                // 呼びかけ待ち中の生活音（in_speech / Recognizing）で休憩や考え中仕草・FPS を乱さない
                let thinking_now = matches!(phase, Phase::Thinking)
                    || (matches!(phase, Phase::Recognizing) && engaged_voice)
                    || dg_want.is_some()
                    || dg_asked.is_some();
                let in_speech_now = cfg
                    .live
                    .as_ref()
                    .and_then(|l| l.mic.as_ref())
                    .is_some_and(|m| m.in_speech());
                let listening_now = (waiting && wake_open_now) || (in_speech_now && engaged_voice);
                let speaking_now = matches!(phase, Phase::Speaking);
                let sleepy_now = sleepy.now();
                let idle_sleepy = mood::is_idle_sleepy(
                    sleepy_now,
                    listening_now,
                    speaking_now,
                    thinking_now || ambient.thinking_weight() > 0.01,
                );
                let hour = crate::notice::local_hour(unix_now_s(), sleepy.offset_s);
                let dark = cfg
                    .live
                    .as_ref()
                    .and_then(|l| l.ext.as_ref())
                    .is_some_and(|x| x.gate.is_dark());
                let pomo_work = cfg
                    .live
                    .as_ref()
                    .and_then(|l| l.pomodoro.as_ref())
                    .is_some_and(|p| p.quiet());
                let pomo_break = pomo_view(cfg.live.as_ref())
                    .is_some_and(|v| v.kind != desk_companion_proto::look::TimerKind::Work);
                let muted_now = cfg
                    .live
                    .as_ref()
                    .and_then(|l| l.inbox.as_ref())
                    .is_some_and(|ic| ic.gate.muted(ic.clock.now()));
                let quiet_for = now.saturating_sub(last_talk_end.max(start));
                let now_unix_s = unix_now_s();
                let local_day = (now_unix_s + sleepy.offset_s).div_euclid(crate::notice::DAY_S);
                if last_life_day != Some(local_day) {
                    last_life_day = Some(local_day);
                    luna_rest.reset_daily_naps();
                }
                let weather_hint = cfg
                    .weather
                    .as_ref()
                    .map(|w| w.climate_hint(now))
                    .unwrap_or_default();
                let (room_cold, _room_hot) = cfg
                    .live
                    .as_ref()
                    .and_then(|l| l.ext.as_ref())
                    .map(|x| x.gate.room_climate(now_unix_s))
                    .unwrap_or((false, false));
                let today_iso = crate::memory::date_of(now_unix_s, sleepy.offset_s);
                let month = crate::memory::parse_month(&today_iso[..7]).map_or(0, |(_, m)| m);
                let winter = matches!(month, 12 | 1 | 2);
                let cold_now = weather_hint.cold || room_cold;
                if let Some(ev) = cfg.live.as_mut().and_then(|l| l.evening.as_mut()) {
                    ev.set_life_note(luna_rest.daily_summary().map(str::to_string));
                }
                if let Some(rw) = cfg.live.as_mut().and_then(|l| l.room_watch.as_mut()) {
                    let watch_busy = !matches!(phase, Phase::Waiting)
                        || listening_now
                        || thinking_now
                        || speaking_now
                        || story_now
                        || script_busy
                        || radio_now
                        || evening_now
                        || evening_gen
                        || cfg.memory.as_ref().is_some_and(crate::memory::Memory::has_job);
                    let wctx = crate::vision::WatchCtx {
                        now_ms: now,
                        local_day,
                        hour,
                        dark,
                        pomo_work,
                        muted: muted_now,
                        sleeping: ambient_on && rest_pose.state.is_sleeping_like(),
                        busy: watch_busy,
                        quiet_for_ms: quiet_for,
                        winter,
                        cold: cold_now,
                    };
                    let (say, note) = rw.tick(wctx);
                    if let Some(n) = note {
                        log.line(n);
                    }
                    if let Some(line) = say {
                        if watch_due.is_none() {
                            watch_due = Some(line);
                        }
                    }
                }
                if pomo_work && gestures.playing() {
                    gestures.stop_play();
                }
                let mut doze_nod = false;
                if ambient_on {
                    let can_rest = is_passive_wait(&phase, engaged_voice)
                        && !listening_now
                        && !(story_now || script_busy || radio_now || evening_now);
                    let busy_now = listening_now || speaking_now || thinking_now;
                    let rctx = RestCtx {
                        can_rest,
                        busy: busy_now,
                        playing_cat: gestures.hand() == Hand::Foxtail,
                        cat_present: false,
                        cat_sleeping: false,
                        cat_ignored: false,
                        pomo_work,
                        pomo_break,
                        sleepy_hours: sleepy_now,
                        late_evening: !(6..23).contains(&hour),
                        room_dark: dark,
                        quiet_secs: quiet_for as f32 / 1000.0,
                    };
                    let (rp, revents) = luna_rest.step(dt, rctx);
                    rest_pose = rp;
                    for ev in revents {
                        match ev {
                            RestEvent::StateChanged(s) => {
                                log.line(format!("暮らし: ルナ {}", s.label()));
                            }
                            RestEvent::DozeNod => {
                                doze_nod = true;
                            }
                            RestEvent::CaughtPlaying => {
                                if !turn.felt {
                                    turn.feeling = Emotion::Shy;
                                }
                            }
                            RestEvent::WokenFromSleep => {
                                log.line("暮らし: 居眠りから起きた".into());
                            }
                        }
                    }
                }
                if ambient_on || sleepy.hours.is_some() {
                    let want_blink_ms = if ambient_on && rest_pose.state == LunaRestState::Sleeping
                    {
                        60_000
                    } else if idle_sleepy
                        || (ambient_on && rest_pose.state == LunaRestState::Dozing)
                    {
                        7_000
                    } else {
                        MachineTiming::default().blink_interval_ms()
                    };
                    if want_blink_ms != last_blink_interval_ms {
                        last_blink_interval_ms = want_blink_ms;
                        c.set_blink_interval_ms(want_blink_ms);
                    }
                }
                // r170: 再生済みの出口・口の標本を捨てる（通算の長さはそのまま）
                if let Some(p) = pb.as_ref() {
                    lip.release_before(p.position_ms());
                }
                if turn.timing.get(Mark::VoiceDone).is_some()
                    && pb.as_ref().is_some_and(|p| p.first_sound().is_some())
                    && !turn.sent.is_empty()
                {
                    turn.sent.fill(0);
                    turn.sent.clear();
                    turn.sent.shrink_to_fit();
                }
                let eff_feeling = if ambient_on
                    && luna_rest.has_sleepy_afterglow()
                    && turn.feeling == Emotion::Calm
                {
                    Emotion::Sleepy
                } else {
                    turn.feeling
                };
                let mut target = from_state_with(&st, Profile::Rich);
                // r53: 口の開き（ParamMouthOpenY）だけを鳴らしている声の強さの段に置き換える。口の形（母音）はそのまま
                if mouth_level_on {
                    match pb.as_ref().filter(|p| c.is_speaking() && !p.finished()) {
                        Some(p) => {
                            mouth_level.step(lip.rms_at(p.position_ms()), dt);
                            let open = mouth_level.open();
                            target
                                .values
                                .iter_mut()
                                .filter(|(id, _)| *id == desk_companion_l2d::params::MOUTH_OPEN)
                                .for_each(|(_, v)| *v = open);
                        }
                        None => mouth_level = Default::default(),
                    }
                }
                emotion::apply(&mut target, eff_feeling);
                if idle_sleepy
                    && eff_feeling == Emotion::Calm
                    && (!ambient_on || rest_pose.sleep_depth < 0.05)
                {
                    emotion::apply_idle_sleepy(&mut target);
                }
                if ambient_on {
                    emotion::apply_rest(&mut target, &rest_pose, eff_feeling == Emotion::Calm);
                }
                let mut set = smoother.step(&target, dt);
                if ambient_on {
                    // r91: 返事を考えている・調べものを待っている間は、考えている仕草
                    ambient.set_thinking(thinking_now);
                    if thinking_now && !was_thinking {
                        let pose = ambient.thinking_pose();
                        if last_think_pose != Some(pose) {
                            last_think_pose = Some(pose);
                            log.line(format!("仕草: 考える（{}）", pose.label()));
                        }
                    }
                    was_thinking = thinking_now;
                    set.values.extend(ambient.step_with_rest(
                        dt,
                        st.mouth,
                        eff_feeling,
                        Some(&rest_pose),
                    ));
                    // 2026-11-11: 仕草
                    if let Some(f) = turn.flash.take() {
                        log.line(format!("仕草: {}", f.label()));
                        gestures.flash(f);
                    }
                    let want = if matches!(phase, Phase::Speaking) {
                        turn.hand
                    } else {
                        Hand::Rest
                    };
                    let bored = matches!(phase, Phase::Waiting)
                        && !wake_open_now
                        && !story_now
                        && !script_busy
                        && !pomo_work
                        && !dark
                        && !rest_pose.state.is_sleeping_like()
                        && (pomo_break || quiet_for >= GESTURE_BORED_MS);
                    set.values.extend(gestures.step(dt, want, bored));
                    let tease = gestures.tease().map(|t| t.0);
                    if tease != last_tease {
                        if let Some(t) = tease {
                            log.line(format!("仕草: 猫じゃらしを{}", t.label()));
                        }
                        last_tease = tease;
                    }
                    if gestures.hand() != last_hand {
                        last_hand = gestures.hand();
                        log.line(format!("仕草: 手 {}", last_hand.label()));
                    }
                    // r156: 話し始めと眠い待機中の反応の仕草（物理の前に重ねる）
                    if let Some(kind) = turn.react.take() {
                        let label = reactor.trigger(kind);
                        log.line(format!("仕草: 反応（{label}）"));
                    } else if doze_nod && !reactor.is_active() {
                        let label = reactor.trigger(ReactionKind::NodOff);
                        log.line(format!("仕草: 反応（{label}）"));
                    }
                    set.values.extend(reactor.step_over(dt, &set.values));
                }
                m.update(dt, &set);
                if let Some(bd) = backdrop.as_mut() {
                    if let Some(line) = bd.step(now, hour, dark) {
                        log.line(line);
                    }
                }
                let light_slot = cfg
                    .window
                    .as_ref()
                    .and_then(|w| w.background.as_ref())
                    .map_or_else(
                        || crate::backdrop::DayBands::default().slot(hour),
                        |b| b.bands.slot(hour),
                    );
                let tint = ambient_light.step(now, light_slot, dark);
                let use_tint = backdrop.is_some()
                    && ((tint[0] - 1.0).abs() > 1e-3
                        || (tint[1] - 1.0).abs() > 1e-3
                        || (tint[2] - 1.0).abs() > 1e-3);
                let plate = backdrop.as_ref().map(|b| Plate {
                    px: b.pixels(),
                    w: canvas.width,
                    h: canvas.height,
                    x: 0,
                    y: 0,
                });
                let fs = if use_tint {
                    m.render_layered_fg_alpha(
                        canvas,
                        plate,
                        [0.93, 0.95, 0.97],
                        *framing,
                        [0.0, 0.0],
                    )
                } else {
                    m.render_layered(
                        canvas,
                        plate,
                        [0.93, 0.95, 0.97],
                        *framing,
                        [0.0, 0.0],
                    )
                };
                if use_tint {
                    canvas.to_0rgb_tinted(buf, tint);
                } else {
                    canvas.to_0rgb(buf);
                }
                let mut info = m.panel_info();
                panel.push(info.sway);
                sway_sum += info.sway as f64;
                panel.draw(buf, canvas.width, canvas.height, &info);
                // r108: ポモドーロの残りを画面の下に（窓にも、ブラウザに映す絵にも出る）
                // r144: ポモドーロが動いていなければ声のタイマーの残り
                if let Some(v) =
                    pomo_view(cfg.live.as_ref()).or_else(|| timer_view(cfg.live.as_ref()))
                {
                    desk_companion_l2d::panel::draw_timer(buf, canvas.width, canvas.height, &v);
                }
                if now >= last_title + 250 {
                    info.voice = voice.status();
                    // 誤りは 10 秒だけ題に出す
                    info.error = last_error
                        .as_ref()
                        .filter(|(_, t)| now < t + 10_000)
                        .map(|(e, _)| e.clone());
                    // r55・r20・r107: ON AIR・集中中・黙らせる・ポモドーロの段と残り
                    let mut t = title_with_status(
                        title("desk-companion", &info),
                        radio_now,
                        cfg.live.as_ref(),
                    );
                    // r159: 読み上げの進み（名前は出さない）
                    if let Some(x) = cfg.script_read.as_ref().and_then(|s| s.title()) {
                        t.push_str(&x);
                    }
                    wnd.set_title(&t);
                    last_title = now;
                }
                if let Some(v) = web.as_mut() {
                    for act in v.take_actions() {
                        match act {
                            crate::web_view::WebAction::Play => {
                                if !pomo_work
                                    && !rest_pose.state.is_sleeping_like()
                                    && matches!(phase, Phase::Waiting)
                                {
                                    gestures.play(desk_companion_l2d::gesture::FOXTAIL_HOLD_S);
                                    log.line("Web 操作: 猫じゃらしを出した".into());
                                }
                            }
                            crate::web_view::WebAction::TogglePomo => {
                                if let Some(p) = cfg.live.as_mut().and_then(|l| l.pomodoro.as_mut()) {
                                    let t = p.clock.now();
                                    let _ = p.toggle_key(t);
                                    log.line(format!("Web 操作: 集中（{}）", p.status(t)));
                                }
                            }
                            crate::web_view::WebAction::Talk => {
                                if let Some(l) = cfg.live.as_mut() {
                                    if l.wake.on {
                                        let listening = matches!(phase, Phase::Waiting);
                                        l.wake.button(now, listening);
                                        log.line("Web 操作: 次の 1 回は呼びかけなしで聞く".into());
                                    }
                                }
                            }
                            crate::web_view::WebAction::ToggleMute => {
                                if let Some(l) = cfg.live.as_mut() {
                                    let busy = matches!(phase, Phase::Speaking | Phase::Thinking);
                                    log.line(gate_key(
                                        crate::notice::GateKey::Mute,
                                        l,
                                        busy,
                                        &mut cut_now,
                                    ));
                                }
                            }
                            crate::web_view::WebAction::Look => {
                                if matches!(phase, Phase::Waiting) && chat_ev.is_none() {
                                    crate::discord_audio::set_chat_turn(false);
                                    if let Some(l) = cfg.live.as_mut() {
                                        if l.wake.on {
                                            l.wake.button(now, true);
                                        }
                                    }
                                    turn = Turn::default();
                                    lip.wipe();
                                    cut_now = false;
                                    turn.timing.mark(Mark::SpeechEnd, now);
                                    chat_ev = Some(crate::rec::RecEvent::Heard(
                                        Ok("今の部屋の様子を見て、短く一言コメントして".to_string()),
                                        0,
                                    ));
                                    pb = None;
                                    phase = Phase::Recognizing;
                                    log.line("Web 操作: 部屋の様子を見てもらう".into());
                                }
                            }
                            crate::web_view::WebAction::ToggleWatch => {
                                if let Some(rw) =
                                    cfg.live.as_mut().and_then(|l| l.room_watch.as_mut())
                                {
                                    let paused = rw.toggle_paused();
                                    log.line(format!(
                                        "Web 操作: 部屋見守りを{}",
                                        if paused { "一時停止した" } else { "再開した" }
                                    ));
                                }
                            }
                            crate::web_view::WebAction::Say(text) => {
                                if matches!(phase, Phase::Waiting) && chat_ev.is_none() {
                                    crate::discord_audio::set_chat_turn(false);
                                    if let Some(l) = cfg.live.as_mut() {
                                        if l.wake.on {
                                            l.wake.button(now, true);
                                        }
                                    }
                                    turn = Turn::default();
                                    lip.wipe();
                                    cut_now = false;
                                    turn.timing.mark(Mark::SpeechEnd, now);
                                    log.line(format!(
                                        "Web 操作: テキストで話しかけ（{} 字、{}）",
                                        text.chars().count(),
                                        log.said(&text)
                                    ));
                                    chat_ev = Some(crate::rec::RecEvent::Heard(Ok(text), 0));
                                    pb = None;
                                    phase = Phase::Recognizing;
                                }
                            }
                        }
                    }
                    if now >= last_web_status + 250 {
                        if !reply.is_empty() && reply != last_web_reply {
                            last_web_reply = reply.clone();
                            web_reply_seq += 1;
                        }
                        let phase_code = if matches!(phase, Phase::Speaking) {
                            "speaking"
                        } else if matches!(phase, Phase::Thinking | Phase::Recognizing) {
                            "thinking"
                        } else if listening_now {
                            "listening"
                        } else {
                            "idle"
                        };
                        let emotion_code = match eff_feeling {
                            Emotion::Calm => "calm",
                            Emotion::Happy => "happy",
                            Emotion::Shy => "shy",
                            Emotion::Sad => "sad",
                            Emotion::Troubled => "troubled",
                            Emotion::Surprised => "surprised",
                            Emotion::Sleepy => "sleepy",
                        };
                        let luna_label = if matches!(phase, Phase::Speaking) {
                            "お話し中"
                        } else if listening_now {
                            "聞いている"
                        } else if ambient_on && rest_pose.state != LunaRestState::Awake {
                            rest_pose.state.label()
                        } else {
                            "待機"
                        };
                        let pomo_label = pomo_view(cfg.live.as_ref())
                            .map(|pv| {
                                let label = if pv.kind == desk_companion_proto::look::TimerKind::Work {
                                    "集中"
                                } else {
                                    "休憩"
                                };
                                let m = pv.secs_left / 60;
                                let s = pv.secs_left % 60;
                                format!("{label} {m:02}:{s:02}")
                            })
                            .unwrap_or_default();
                        let (watch_label, watch_paused) = cfg
                            .live
                            .as_ref()
                            .and_then(|l| l.room_watch.as_ref())
                            .map(|rw| (rw.status_label(), rw.is_paused()))
                            .unwrap_or_default();
                        let has_memory = mem_page.is_some();
                        let reply_esc = crate::web_view::json_escape(&last_web_reply);
                        let heard_esc = crate::web_view::json_escape(turn.heard.as_deref().unwrap_or(""));
                        v.set_status(format!(
                            r#"{{"luna":"{luna_label}","phase":"{phase_code}","emotion":"{emotion_code}","reply":"{reply_esc}","reply_seq":{web_reply_seq},"heard":"{heard_esc}","cat":"","pomo":"{pomo_label}","muted":{muted_now},"watch":"{watch_label}","watch_paused":{watch_paused},"has_memory":{has_memory},"has_stories":{has_web_stories}}}"#
                        ));
                        last_web_status = now;
                    }
                    v.offer(buf, canvas.width, canvas.height);
                }
                follow_step(follow.as_mut(), wnd, now, log);
                let calm = is_passive_wait(&phase, engaged_voice)
                    && !listening_now
                    && !(story_now || script_busy || radio_now)
                    && now.saturating_sub(last_talk_end.max(start)) >= CALM_AFTER_MS
                    && gestures.hand() == Hand::Rest
                    && !reactor.is_active()
                    && (!ambient_on || !rest_pose.needs_full_fps);
                let deep_sleep =
                    (ambient_on && rest_pose.state.is_sleeping_like()) || idle_sleepy;
                let web_viewers = web.as_ref().map_or(0, crate::web_view::WebView::viewers);
                let want_fps =
                    staged_frame_rate(fps_full, fps_calm, calm, deep_sleep, dark, web_viewers);
                if want_fps != fps_now {
                    wnd.set_target_fps(want_fps as usize);
                    log.line(format!("窓: 1 秒に {want_fps} 枚まで描く"));
                    fps_now = want_fps;
                }
                let want_threads = if calm { threads_calm } else { threads_full };
                if want_threads != threads_now {
                    m.set_render_threads(want_threads);
                    threads_now = want_threads;
                }
                let _ = wnd.update_with_buffer(buf, canvas.width, canvas.height);
                frames += 1;
                render_sum += fs.render_us;
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            #[cfg(not(feature = "live2d"))]
            {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
    // r48: 窓を閉じて終わったときも、要約の頼みを待って動いている印を消す（Done で済んでいれば何もしない）
    if let Some(m) = cfg.memory.as_mut() {
        let mut notes = Vec::new();
        m.finish(&mut notes);
        notes.into_iter().for_each(|n| log.line(n));
    }
    // r155: 夜のふりかえりのバックグラウンド生成が走っていれば止めて回収する
    if let Some(ev) = cfg.live.as_mut().and_then(|l| l.evening.as_mut()) {
        ev.finish();
    }
    #[cfg(feature = "live2d")]
    if frames > 0 {
        log.line(format!(
            "窓: {frames} コマ、描く平均 {} us、揺れ（振り子の速さの合計）の平均 {:.3}、ゆらぎ {}",
            render_sum / frames as u128,
            sway_sum / frames as f64,
            if ambient_on { "あり" } else { "なし" }
        ));
    }
    if let Some(o) = out.get_opt() {
        if let Some(n) = o.take_note() {
            log.line(n);
        }
        log.line(o.buffer_line());
    }
    log_summary(&results, &latency, llm.is_some(), log);
    if let Some(l) = cfg.live.as_ref().filter(|l| l.mic_reopen) {
        if let Some(n) = l.mic.as_ref().map(|m| m.reopen_count()) {
            log.line(format!("まとめ（マイク）: 開き直し {n} 回"));
        }
    }
    if let Some(b) = cfg.live.as_ref().and_then(|l| l.listen_bc.as_ref()) {
        log.line(format!(
            "まとめ（あいづち、r135）: 聞いている間に {} 回（段 {}）",
            b.total,
            b.level.label()
        ));
    }
    results
}

/// ウェイクワード有効時は呼びかけ窓が開いている間だけ生活音を会話中扱いする。
fn voice_engaged(wake_on: bool, wake_open: bool) -> bool {
    !wake_on || wake_open
}

/// 待機中（または呼びかけ待ち中の生活音チェックの `Recognizing`）か。
/// 呼びかけ待ち中の生活音チェックで FPS 上下・休憩途切れ・KeepWarm リセットを起こさないために使う。
fn is_passive_wait(phase: &Phase, engaged_voice: bool) -> bool {
    matches!(phase, Phase::Waiting) || (matches!(phase, Phase::Recognizing) && !engaged_voice)
}

/// 静かな間の段階的フレームレート（居眠り・消灯・視聴者なし時はさらに CPU を抑える）。
#[cfg_attr(not(feature = "live2d"), allow(dead_code))]
fn staged_frame_rate(
    full: u32,
    calm: u32,
    is_calm: bool,
    deep_sleep: bool,
    dark: bool,
    web_viewers: usize,
) -> u32 {
    let base = frame_rate(full, calm, is_calm);
    if !is_calm || calm == 0 || web_viewers > 0 {
        return base;
    }
    if dark && deep_sleep {
        base.min(4)
    } else if dark || deep_sleep {
        base.min(8)
    } else {
        base
    }
}

#[cfg(test)]
mod staged_fps_tests {
    use super::{is_passive_wait, staged_frame_rate, voice_engaged, Phase};

    #[test]
    fn staged_frame_rate_drops_further_when_sleeping_or_dark_without_viewers() {
        assert_eq!(staged_frame_rate(30, 15, false, true, true, 0), 30);
        assert_eq!(staged_frame_rate(30, 15, true, false, false, 0), 15);
        assert_eq!(staged_frame_rate(30, 15, true, true, false, 0), 8);
        assert_eq!(staged_frame_rate(30, 15, true, false, true, 0), 8);
        assert_eq!(staged_frame_rate(30, 15, true, true, true, 0), 4);
        assert_eq!(staged_frame_rate(30, 15, true, true, true, 1), 15);
    }

    #[test]
    fn voice_engaged_ignores_ambient_noise_when_wake_window_closed() {
        assert!(!voice_engaged(true, false));
        assert!(voice_engaged(true, true));
        assert!(voice_engaged(false, false));
    }

    #[test]
    fn passive_wait_treats_background_recognizing_as_waiting() {
        assert!(is_passive_wait(&Phase::Waiting, false));
        assert!(is_passive_wait(&Phase::Waiting, true));
        assert!(is_passive_wait(&Phase::Recognizing, false));
        assert!(!is_passive_wait(&Phase::Recognizing, true));
        assert!(!is_passive_wait(&Phase::Thinking, false));
        assert!(!is_passive_wait(&Phase::Speaking, false));
    }
}
