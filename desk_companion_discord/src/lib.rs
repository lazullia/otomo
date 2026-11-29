//! discord-bridge の、Discord に触れない部分（箱で試せるところ）。
//!
//! - [`config`]: 設定の JSON
//! - [`chat`]: チャットの書き込みを受けるかの判断と、長い返事の分け方
//! - [`report`]: task-runner の作業の報告を読み、全文と件名だけの 2 つの形にする
//! - [`presence`]: 通話に入るか・出るかの判断（オーナーと 2 人きりのときだけ入る）
//! - [`stay`]: チャットの「ここにいて」で覚える、ほかの人がいても居座るチャンネル
//! - [`play`]: companion から届いた相棒の声を、songbird に渡す読み口にする
//! - [`echo`]: `--echo`（companion なしで、話した声を話し終えたあとに返す。Discord とのつながりの確かめ用）
//! - [`link`]: companion の Unix ソケットへの行き来（切れたらつなぎ直す）
pub mod activity;
pub mod chat;
pub mod config;
pub mod echo;
pub mod link;
pub mod play;
pub mod presence;
pub mod report;
pub mod stay;

/// Discord から受け取る声の形（songbird に頼んで、このモノラル・周波数で解いてもらう）。
pub const RX_RATE: u32 = 16_000;
/// 受け取りの 1 刻み（songbird は 20 ms ごとに知らせる）。
pub const RX_TICK_SAMPLES: usize = (RX_RATE / 50) as usize;
