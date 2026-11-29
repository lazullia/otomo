//! r154: Tech Ticker 連携のアドオン `ticker-bridge`（既定オフ）。
//!
//! - Tech Ticker が書くスナップショット JSON（秘密なし）を読み、大きく動いた銘柄を本体の `--ext-events` の Unix ソケットへ 1 行 JSON で渡す。
//!   形は他アドオンと同じ `{"source","kind","entity","value","ts","prompt","fallback","priority"}`（source は `"ticker"`）。
//! - 同じ `session_day` のあいだ、同じ銘柄は 1 回だけ。
//! - 夜間の無音（既定 `22:00-07:00` JST）のあいだは送らずに覚えておき、明けたら（`digest: true` なら）最大 4 銘柄の `stock_digest` を 1 回だけ送る（12 時間超で破棄）。
//! - 記録（標準エラー）には件数・銘柄名・種別だけを出し、価格や騰落率などの数値は出さない。

pub mod config;
pub mod quota;
pub mod rules;
pub mod snapshot;
pub mod state;

/// r157: 知らせの source。AI の利用枠（`quota_*`）は `"quota"`（本体の記憶で「枠」と数える）、ほかは今どおり `"ticker"`。
pub fn source_of(kind: &str) -> &'static str {
    if kind.starts_with("quota_") {
        "quota"
    } else {
        "ticker"
    }
}

/// 本体へ渡す 1 行（改行で終わる）。
pub fn event_line(f: &rules::Fire, ts: f64) -> String {
    desk_companion_bridge::event_line(
        source_of(f.kind),
        &f.event(),
        desk_companion_bridge::round_ms(ts),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rules::Fire;

    #[test]
    fn event_line_json_shape() {
        let f = Fire {
            kind: "stock_move",
            entity: "ticker.NVDA".into(),
            value: "NVDA +3.8%".into(),
            prompt: config::DEFAULT_PROMPT.into(),
            fallback: "NVDA +3.8%、大きく動いてるよ。".into(),
            priority: "normal".into(),
            symbol_count: 1,
        };
        let line = event_line(&f, 1_763_150_000.123_4);
        assert!(line.ends_with('\n'));
        let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(v["source"], "ticker");
        assert_eq!(v["kind"], "stock_move");
        assert_eq!(v["entity"], "ticker.NVDA");
        assert_eq!(v["value"], "NVDA +3.8%");
        assert_eq!(v["ts"], 1_763_150_000.123);
        assert_eq!(v["priority"], "normal");
        assert_eq!(v["prompt"], config::DEFAULT_PROMPT);
        assert_eq!(v["fallback"], "NVDA +3.8%、大きく動いてるよ。");
        assert_eq!(v.as_object().unwrap().len(), 8);
    }

    #[test]
    fn r157_quota_event_line_uses_quota_source() {
        let f = Fire {
            kind: "quota_low",
            entity: "quota.claude_code.claude.5h".into(),
            value: "Claudeの5時間枠 15%".into(),
            prompt: config::DEFAULT_QUOTA_PROMPT.into(),
            fallback: "Claudeの5時間枠が15%まで減ったよ。".into(),
            priority: "normal".into(),
            symbol_count: 1,
        };
        let v: serde_json::Value =
            serde_json::from_str(event_line(&f, 1_763_150_000.0).trim()).unwrap();
        assert_eq!(v["source"], "quota");
        assert_eq!(v["kind"], "quota_low");
        assert_eq!(v["entity"], "quota.claude_code.claude.5h");
        assert_eq!(v["value"], "Claudeの5時間枠 15%");
        assert_eq!(source_of("stock_digest"), "ticker");
        assert_eq!(source_of("quota_digest"), "quota");
    }
}
