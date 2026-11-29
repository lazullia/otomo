//! r41: カレンダー連携のアドオン `cal-bridge`（既定オフ）。本体（companion）はカレンダーを知らない。
//!
//! - 予定は ICS（RFC 5545）を読む。ローカルのファイル、または秘密の URL（`curl` を子プロセスで呼ぶ。TLS はこの crate に持たない）
//! - 「予定の N 分前に一言」（`pre_event`）を本体の `--ext-events` の Unix ソケットへ 1 行 JSON で渡す。
//!   形は ha-bridge と同じ `{"source","kind","entity","value","ts","prompt","fallback","priority"}`（source は "cal"）
//! - 話す決まり（夜間の無音・1 時間の上限・待ち行列と TTL・会話中）は本体（`--ext-*`）。ここは「いつ・何を」だけ
//! - r56: `--once`（1 回まわって終わる）と `--dry-run`（読んで数えるだけ。送らない。数・種類・時刻だけを出す）は `dry` と bin
//! - r103: 任意の `agenda` で今日の予定をファイルに書き出す（本体が朝の一言で読む）
//! - 予定名は既定で LLM・記録に渡さない（`include_title: false`）。URL は記録・エラー・`--check-config` に出さない
pub mod agenda;
pub mod config;
pub mod dry;
pub mod fetch;
pub mod ics;
pub mod rules;
pub mod time;

/// 本体へ渡す 1 行（改行で終わる）。
pub fn event_line(f: &rules::Fire, ts: f64) -> String {
    desk_companion_bridge::event_line("cal", &f.event(), desk_companion_bridge::round_ms(ts))
}
