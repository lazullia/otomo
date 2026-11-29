//! r42: mail-bridge（既定オフ）。ローカルの .eml / Maildir の新着を見て、
//! - 設定した送り主・ラベル・キーワードに一致したら「〇〇さんからメールが来たよ」（件名・本文は渡さない）
//! - ルールの点数で怪しいと判断したら「怪しいメールが来てるよ、開かないでね」（中身は渡さない）
//!
//! を本体の `--ext-events` の Unix ソケットへ 1 行 JSON で渡す。
//! 判定は目安。見逃しも誤検知もある。黙っていても安全とは限らない。
pub mod config;
pub mod html;
pub mod imap;
pub mod mime;
pub mod rules;
pub mod sanitize;
pub mod scan;

use config::Config;
use rules::Verdict;
use std::collections::HashMap;

pub const FALLBACK_SUSPICIOUS: &str = "怪しいメールが来てるよ、開かないでね。";
/// 怪しいメールの頼み（メールの中身は一切入れない固定の文）
pub const PROMPT_SUSPICIOUS: &str =
    "怪しいかもしれないメールが届いたので、開かないように一言でやさしく注意してください。中身は分からないので言わないこと。";
pub const PROMPT_NEW: &str =
    "メールが届いたことを、値の呼び名だけを使って一言で知らせてください。件名や中身は分からないので言わないこと。";
pub const PROMPT_NEW_ANON: &str =
    "重要そうなメールが届いたことを一言で知らせてください。送り主・件名・中身は分からないので言わないこと。";
pub const FALLBACK_ANON: &str = "メールが来たよ（重要）。";

/// FNV-1a 64（匿名 ID 用。暗号用ではない）
pub fn fnv(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Notify,
    Suspicious,
    /// 何もしない（理由: "none" / "rate" / "blocked" / "doubtful" / "suspicious-rate"）
    Skip(&'static str),
}

#[derive(Debug, Clone)]
pub struct Out {
    pub decision: Decision,
    /// 送る 1 行 JSON（改行付き）
    pub line: Option<String>,
    /// 記録用の匿名 ID（送り主ごと。起動ごとに変わる）
    pub id: String,
}

/// 間隔・上限・送り主の一時停止を覚える（メモリだけ）
pub struct Bridge {
    pub cfg: Config,
    salt: u64,
    notify_last: HashMap<u64, f64>,
    notify_day: (i64, u32),
    susp_domain_last: HashMap<u64, f64>,
    susp_day: (i64, u32),
    blocked: HashMap<u64, f64>,
}

impl Bridge {
    pub fn new(cfg: Config, salt: u64) -> Self {
        Self {
            cfg,
            salt,
            notify_last: HashMap::new(),
            notify_day: (i64::MIN, 0),
            susp_domain_last: HashMap::new(),
            susp_day: (i64::MIN, 0),
            blocked: HashMap::new(),
        }
    }

    fn h(&self, s: &str) -> u64 {
        let mut v = self.salt.to_le_bytes().to_vec();
        v.extend_from_slice(s.as_bytes());
        fnv(&v)
    }

    pub fn anon(&self, s: &str) -> String {
        format!("{:08x}", self.h(s) >> 32)
    }

    /// 1 通の判定を決める。`now` は UNIX 秒、`day` は日付の番号（JST の日付など、呼ぶ側が決める）
    pub fn decide(&mut self, v: &Verdict, now: f64, day: i64) -> Out {
        let sender = self.h(&v.from_addr);
        let dom = self.h(&v.from_org);
        let id = self.anon(&v.from_addr);
        let s = &self.cfg.suspicious;
        if v.score.suspicious {
            // 怪しいと判断した送り主は、しばらく通常の知らせを出さない（同じメールでも二重にしない）
            self.blocked.insert(sender, now + s.sender_block_h * 3600.0);
            if self.susp_day.0 != day {
                self.susp_day = (day, 0);
            }
            let recent = self
                .susp_domain_last
                .get(&dom)
                .is_some_and(|t| now - t < s.domain_window_min * 60.0);
            if recent || self.susp_day.1 >= s.max_per_day {
                return Out {
                    decision: Decision::Skip("suspicious-rate"),
                    line: None,
                    id,
                };
            }
            self.susp_domain_last.insert(dom, now);
            self.susp_day.1 += 1;
            let line = event_line(
                "mail_suspicious",
                &format!("mail-s-{}", self.anon(&v.from_org)),
                "怪しいメール",
                PROMPT_SUSPICIOUS,
                FALLBACK_SUSPICIOUS,
                &s.priority,
                now,
            );
            return Out {
                decision: Decision::Suspicious,
                line: Some(line),
                id,
            };
        }
        let Some(hit) = &v.notify else {
            return Out {
                decision: Decision::Skip("none"),
                line: None,
                id,
            };
        };
        if self.blocked.get(&sender).is_some_and(|until| now < *until) {
            return Out {
                decision: Decision::Skip("blocked"),
                line: None,
                id,
            };
        }
        let n = &self.cfg.notify;
        // 怪しい知らせには届かないが疑わしい（なりすましかもしれない）ものに「〇〇さんから」とは言わない
        if v.score.score > n.max_doubt_score
            || v.score
                .codes
                .iter()
                .any(|c| *c == "AUTH_DMARC_FAIL" || *c == "AUTH_FAIL")
        {
            return Out {
                decision: Decision::Skip("doubtful"),
                line: None,
                id,
            };
        }
        if self.notify_day.0 != day {
            self.notify_day = (day, 0);
        }
        let recent = self
            .notify_last
            .get(&sender)
            .is_some_and(|t| now - t < n.min_interval_min * 60.0);
        if recent || self.notify_day.1 >= n.max_per_day {
            return Out {
                decision: Decision::Skip("rate"),
                line: None,
                id,
            };
        }
        self.notify_last.insert(sender, now);
        self.notify_day.1 += 1;
        let line = match &hit.name {
            Some(nm) if hit.why.contains(&"sender") => event_line(
                "mail_new",
                &format!("mail-{id}"),
                nm,
                PROMPT_NEW,
                &format!("{}からメールが来たよ。", sanitize::with_honorific(nm)),
                &n.priority,
                now,
            ),
            _ => event_line(
                "mail_new",
                &format!("mail-{id}"),
                "",
                PROMPT_NEW_ANON,
                FALLBACK_ANON,
                &n.priority,
                now,
            ),
        };
        Out {
            decision: Decision::Notify,
            line: Some(line),
            id,
        }
    }
}

/// 本体の `--ext-events` へ渡す 1 行（改行付き）
pub fn event_line(
    kind: &str,
    entity: &str,
    value: &str,
    prompt: &str,
    fallback: &str,
    prio: &str,
    ts: f64,
) -> String {
    let e = desk_companion_bridge::Event {
        kind,
        entity,
        value,
        prompt,
        fallback,
        priority: prio,
    };
    desk_companion_bridge::event_line("mail", &e, ts)
}

/// 判定の記録（`--dry-run` と標準エラー用）。理由コードと点数だけ
pub fn describe(v: &Verdict, d: &Decision) -> String {
    let what = match d {
        Decision::Notify => "notify".to_string(),
        Decision::Suspicious => "suspicious".to_string(),
        Decision::Skip(r) => format!("none({r})"),
    };
    let why = v
        .notify
        .as_ref()
        .map(|h| h.why.join("+"))
        .unwrap_or_else(|| "-".into());
    format!(
        "{what} score={} strong={} codes={} match={why}{}",
        v.score.score,
        v.score.strong,
        if v.score.codes.is_empty() {
            "-".to_string()
        } else {
            v.score.codes.join(",")
        },
        if v.score.trusted_pass {
            " trusted_pass"
        } else {
            ""
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(addr: &str, suspicious: bool, score: u32, name: Option<&str>) -> Verdict {
        Verdict {
            from_addr: addr.into(),
            from_org: mime::org_domain(&mime::domain_of(addr)),
            notify: Some(rules::NotifyHit {
                name: name.map(str::to_string),
                why: vec!["sender"],
            }),
            score: rules::Score {
                score,
                strong: if suspicious { 2 } else { 0 },
                codes: vec![],
                suspicious,
                trusted_pass: false,
            },
        }
    }
    fn cfg() -> Config {
        config::parse(r#"{"suspicious":{"max_per_day":2,"domain_window_min":60}}"#).unwrap()
    }

    #[test]
    fn suspicious_wins_and_blocks_sender() {
        let mut b = Bridge::new(cfg(), 1);
        let o = b.decide(
            &verdict("a@example.com", true, 9, Some("たろう")),
            1000.0,
            1,
        );
        assert_eq!(o.decision, Decision::Suspicious);
        let l: serde_json::Value = serde_json::from_str(o.line.as_ref().unwrap()).unwrap();
        assert_eq!(l["kind"], "mail_suspicious");
        assert_eq!(l["fallback"], FALLBACK_SUSPICIOUS);
        assert!(!o.line.unwrap().contains("たろう"));
        // 同じ送り主のふつうのメールも、しばらく「〇〇さんから」と言わない
        let o = b.decide(
            &verdict("a@example.com", false, 0, Some("たろう")),
            2000.0,
            1,
        );
        assert_eq!(o.decision, Decision::Skip("blocked"));
        let o = b.decide(
            &verdict("a@example.com", false, 0, Some("たろう")),
            1000.0 + 25.0 * 3600.0,
            2,
        );
        assert_eq!(o.decision, Decision::Notify);
    }

    #[test]
    fn rate_limits() {
        let mut b = Bridge::new(cfg(), 1);
        // 怪しい: 同じドメインは 60 分あける、1 日 2 回
        assert_eq!(
            b.decide(&verdict("a@x.example", true, 9, None), 0.0, 1)
                .decision,
            Decision::Suspicious
        );
        assert_eq!(
            b.decide(&verdict("b@x.example", true, 9, None), 600.0, 1)
                .decision,
            Decision::Skip("suspicious-rate")
        );
        assert_eq!(
            b.decide(&verdict("c@y.example", true, 9, None), 700.0, 1)
                .decision,
            Decision::Suspicious
        );
        assert_eq!(
            b.decide(&verdict("d@z.example", true, 9, None), 800.0, 1)
                .decision,
            Decision::Skip("suspicious-rate")
        );
        assert_eq!(
            b.decide(&verdict("d@z.example", true, 9, None), 900.0, 2)
                .decision,
            Decision::Suspicious
        );
        // 通常: 同じ送り主は 10 分あける
        assert_eq!(
            b.decide(&verdict("f@w.example", false, 0, Some("a")), 0.0, 1)
                .decision,
            Decision::Notify
        );
        assert_eq!(
            b.decide(&verdict("f@w.example", false, 0, Some("a")), 300.0, 1)
                .decision,
            Decision::Skip("rate")
        );
        assert_eq!(
            b.decide(&verdict("f@w.example", false, 0, Some("a")), 601.0, 1)
                .decision,
            Decision::Notify
        );
        // 疑わしい（点数が高い）ものは通常の知らせを出さない
        assert_eq!(
            b.decide(&verdict("g@w.example", false, 5, Some("a")), 0.0, 1)
                .decision,
            Decision::Skip("doubtful")
        );
    }

    #[test]
    fn event_shapes() {
        let mut b = Bridge::new(cfg(), 1);
        let o = b.decide(&verdict("a@example.com", false, 0, Some("たろう")), 0.0, 1);
        let l: serde_json::Value = serde_json::from_str(o.line.as_ref().unwrap()).unwrap();
        assert_eq!(l["source"], "mail");
        assert_eq!(l["kind"], "mail_new");
        assert_eq!(l["value"], "たろう");
        assert_eq!(l["fallback"], "たろうさんからメールが来たよ。");
        assert!(l["entity"].as_str().unwrap().starts_with("mail-"));
        assert!(!o.line.unwrap().contains("example"));
        let mut v = verdict("z@example.org", false, 0, None);
        v.notify.as_mut().unwrap().why = vec!["label"];
        let l: serde_json::Value =
            serde_json::from_str(&b.decide(&v, 0.0, 1).line.unwrap()).unwrap();
        assert_eq!(
            (l["value"].as_str(), l["fallback"].as_str()),
            (Some(""), Some(FALLBACK_ANON))
        );
    }
}
