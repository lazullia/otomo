//! desk-companion の常駐の流れ（コマンド `companion`。コマンドラインで動かす。r3 の .app は使わない・作り直さない）。
//!
//! - `run`: 一連の流れを回す本体（窓・音の出口・声の作り手・聞き取り・返事をつなぐ）
//! - `listen`: マイクを開いたままにして、話し始め・話し終えを音の強さで見つける（常駐の入力）
//! - `rec`: 聞き取りの継ぎ目。proto の `SpeechRecognizer`（Haas・決めた文を返す偽物）を別のスレッドで動かす
//! - `llm`: 返事を考える部分（llama-server へ HTTP・固定の返事。別のスレッドで、失敗したら固定の返事に戻す）
//! - `voice`: 声の作り手の継ぎ目（`VoiceSource`）。Irodori・OS の声（`tts`。Mac だけ）・確かめ用の合成の声、文の区切り、代わりの声
//! - `irodori`: Irodori-TTS を別の処理として常駐させる声の作り手（時間切れ・終わり・崩れの見張りと立て直し）
//! - `calib`・`veval`: 声の主に合わせる母音の基準を準備のときに作る（かなから正解の母音を作る）
//! - `streamlip`: 届いた分の声から口の並びを作り直す
//! - `mouthlevel`: r53。声の強さから口の開きを 3 段で決める（`--mouth-voice-level`、既定オフ）
//! - `mood`: 聞き取った文と返事の文から、話すときの感情を言葉で決める
//! - `inbox`: r18。作業の結果の知らせ（置き場の JSON を読み、声で伝え、読んだ印を付ける）
//! - `radio`: r55。決めた時刻に 1 日 1 回のラジオふうの一言（`--radio-briefing`、既定オフ）
//! - `schedule`: 声で決める時刻の差し替え（「明日のお薬を21時にして」。お薬とラジオの一言の明日の分）
//! - `music`: 「〜かけて」で YouTube Music の検索を開き、止める・次はメディアキー。聞いている間と話している間は音楽だけを下げる（`--music`、既定オフ）
//! - `evening`: r155。夜に 1 日 1 回、今日の予定・会話・件数を短くふりかえる一言（`--evening-recap`、既定オフ）
//! - `shiori_night`: r166。夜間の無音に Irodori を下ろし、shiori-bert でその日の会話を話題ごとに区切る（`--shiori-night`、既定オフ）
//! - `audio_out`: 音の出口（cpal）。`timing`: 応答の時間の区切り。`reply`: 固定の返事。`wav16`: WAV の読み
//! - `asr_eval`: r162。オーナーが手で動かす読み上げの録音と Haas の採点（`companion asr-eval`。live からは使わない）
//! - `backdrop`: r150。VTuber ふうの背景画像（時間帯と部屋の暗さで切り替え・クロスフェード、`--background-dir`、既定オフ）

pub mod asr_eval;
pub mod asr_fix;
pub mod audio_out;
pub mod backdrop;
pub mod vision;
pub mod barge;
pub mod delegate;
pub mod search_judge;
pub mod plan_critique;
pub mod discord_audio;
pub mod evening;
pub mod shiori_night;
pub mod calib;
pub mod context;
pub mod ext;
pub mod fragment;
pub mod gap_stretch;
pub mod heard_doubt;
pub mod glitch;
pub mod grokbot;
pub mod inbox;
pub mod irodori;
pub mod jis_kanji;
pub mod listen;
pub mod llm;
pub mod llm_stream;
pub mod mailcal;
pub mod medicine;
pub mod schedule;
pub mod memory;
pub mod mood;
pub mod mouthlevel;
pub mod music;
pub mod nightmail;
pub mod notice;
pub mod pomodoro;
pub mod timer;
pub mod tone;
pub mod radio;
pub mod rec;
pub mod reply;
pub mod research_guard;
pub mod run;
pub mod streamlip;
pub mod timing;
pub mod touch;
pub mod trivial;
pub mod tts_join;
pub mod turn_end;
#[cfg(target_os = "macos")]
pub mod tts;
pub mod veval;
pub mod voice;
pub mod wake;
pub mod screens;
pub mod story;
pub mod script_read;
pub mod story_drop;
pub mod task_ask;
pub mod weather;
pub mod web_view;
pub mod wav16;
pub mod wsola;
