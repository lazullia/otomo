//! r36: Home Assistant（HA）連携のアドオン `ha-bridge`。本体（companion）は HA を知らない。
//!
//! - HA の WebSocket API に外向きにつなぎ（Mac 側にポートを開けない）、`get_states` で今の値を読んでから
//!   `state_changed` を受ける。初期状態では話さない
//! - イベント側の抑制（ちらつきの debounce・座席の min-interval・気温のヒステリシスと冷却）はここ（`rules`）
//! - 話す決まり（夜間の無音・1 時間の上限・待ち行列と TTL・会話中）は本体（`--ext-*`）
//! - 本体へは Unix ソケットに 1 行 JSON（`{"source","kind","entity","value","ts","prompt","fallback","priority"}`）
//! - r56: `--dry-run [--replay 台本]` はつながず・トークンを読まず・送らない（`dry`）
//! - トークンは環境変数 `HA_TOKEN` か、リポジトリの外のファイル（`token_file`）から。記録・エラーには出さない
pub mod config;
pub mod dry;
pub mod ha;
pub mod rules;
pub mod token;
pub mod ws;
