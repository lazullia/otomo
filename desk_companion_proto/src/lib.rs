//! desk-companion の状態と口の動き（std だけ。外部の crate なし）。
//!
//! - `state`: mock の 5 状態を表す型（表示・口の動き・表情・待機・まばたき）
//! - `boundary`: DC-ADR-7 の境界（表情の指定・口の動き・待機の動き）を trait で置く。
//!   まばたきと表示は境界の 3 語に無いので、別の trait に分けている
//! - `clock`: 時刻を外から渡す（テストでは寝ないで進める）
//! - `machine`: 切り替えの部分（同じコマンドと時刻の並びからは同じ状態の並びを作る）
//! - `conductor`: 切り替えの部分と口の並びをつなぎ、音の出口の位置に合わせて口を動かす
//! - `vowel`: 声から母音を取り出す（口の形）
//! - `lipsync`: (時刻, 母音 / 音量) の並びを口の形の並びに写す純粋な部分
//! - `audio`: 音声をメモリの中だけで持つ型と、音声の出口・入口・聞き取りの継ぎ目（偽物だけ実装）
//! - `audio_link`: companion と discord-bridge の間で音を運ぶ枠（バイト列の組み立てと読みだけ。通信はしない）

pub mod audio;
pub mod audio_link;
pub mod boundary;
pub mod clock;
pub mod conductor;
pub mod lipsync;
pub mod look;
pub mod machine;
pub mod state;
pub mod vowel;
