//! r157: AI の利用枠（Antigravity / Claude Code）の残りが少ないときの一言の判定（純粋ロジック、既定オフ）。
//!
//! - `quota.enabled: false`（既定）なら呼ばれない（`rules::Engine::tick` が見ない）。
//! - `quotas_updated_at` が `quota.max_age_s` 以内の読みだけを見る（株の鮮度とは独立）。
//! - 残量 ≤ `threshold_pct` で 1 回だけ `quota_low`。同じ `source:pool:window` は再武装するまで繰り返さない。
//! - 再武装: 残量が `threshold_pct + rearm_margin` 以上に戻る、または知らせたときの `resets_at` を過ぎた新しい読み。
//! - 夜間の無音の間は話さず、`digest: true` なら保留して明けに 1 回 `quota_digest`（残量の少ない順に最大 4 件、12 時間超で破棄）。
//!   `digest: false` なら保留も発火済みにもしないので、明けの新しい読みでまだ少なければ個別に `quota_low` を送る。
use crate::config::QuotaConfig;
use crate::rules::{Fire, TickOutcome, DIGEST_MAX_AGE_S, DIGEST_MAX_SYMBOLS};
use crate::snapshot::{QuotaReading, Snapshot};
use crate::state::{PersistState, QuotaFired, QuotaPending};

/// 本体は value / fallback を 80 文字で切るので、まとめはこれに収まる件数にする。
pub const EVENT_TEXT_MAX: usize = 80;
/// 発火済みの枠を覚える上限（古いものから忘れる）。
pub const FIRED_MAX: usize = 64;

/// 表示用の整数%（0〜100）。
pub fn pct_int(p: f64) -> u8 {
    p.round().clamp(0.0, 100.0) as u8
}

/// 識別子から作る声用の名前（例: `claude_code:claude:5h` → `Claudeの5時間枠`、`agy:gemini:week` → `Antigravity geminiの週枠`）。
pub fn default_label(source: &str, pool: &str, window: &str) -> String {
    let src = match source {
        "agy" => "Antigravity",
        "claude_code" => "Claude",
        _ => "AI",
    };
    let win = match window {
        "week" | "weekly" | "7d" => "週",
        "day" | "daily" | "1d" | "24h" => "1日",
        "5h" => "5時間",
        w => w,
    };
    if pool == "claude" || pool == source {
        format!("{src}の{win}枠")
    } else {
        format!("{src} {pool}の{win}枠")
    }
}

fn label_of(r: &QuotaReading) -> String {
    r.label
        .clone()
        .unwrap_or_else(|| default_label(&r.source, &r.pool, &r.window))
}

fn label_for_id(id: &str, snap: Option<&Snapshot>) -> String {
    if let Some(r) = snap.and_then(|s| s.quotas.iter().find(|r| r.id() == id)) {
        return label_of(r);
    }
    let mut it = id.splitn(3, ':');
    let (s, p, w) = (
        it.next().unwrap_or(""),
        it.next().unwrap_or(""),
        it.next().unwrap_or(""),
    );
    default_label(s, p, w)
}

/// 声で読む言い方（例: `Claudeの5時間枠が15%まで減った`）。
pub fn say_low(label: &str, pct: u8) -> String {
    format!("{label}が{pct}%まで減った")
}

fn entity_of(id: &str) -> String {
    format!("quota.{}", id.replace(':', "."))
}

fn build_low(cfg: &QuotaConfig, r: &QuotaReading) -> Fire {
    let label = label_of(r);
    let pct = pct_int(r.remaining_pct);
    let value = format!("{label} {pct}%");
    let fallback = cfg
        .fallback
        .replace("{value}", &value)
        .replace("{say}", &say_low(&label, pct));
    Fire {
        kind: "quota_low",
        entity: entity_of(&r.id()),
        value,
        prompt: cfg.prompt.clone(),
        fallback,
        priority: cfg.priority.clone(),
        symbol_count: 1,
    }
}

fn build_digest(cfg: &QuotaConfig, pending: &[QuotaPending], snap: Option<&Snapshot>) -> Fire {
    let mut sorted = pending.to_vec();
    sorted.sort_by(|a, b| a.pct.cmp(&b.pct).then_with(|| a.id.cmp(&b.id)));
    sorted.truncate(DIGEST_MAX_SYMBOLS);
    let render = |items: &[QuotaPending]| {
        let labels: Vec<String> = items.iter().map(|e| label_for_id(&e.id, snap)).collect();
        let value = items
            .iter()
            .zip(&labels)
            .map(|(e, l)| format!("{l} {}%", e.pct))
            .collect::<Vec<_>>()
            .join("、");
        let say = items
            .iter()
            .zip(&labels)
            .map(|(e, l)| format!("{l}が{}%", e.pct))
            .collect::<Vec<_>>()
            .join("、");
        let fallback = cfg
            .digest_fallback
            .replace("{value}", &value)
            .replace("{say}", &say);
        (value, fallback)
    };
    let (mut value, mut fallback) = render(&sorted);
    // 本体で途中で切られないよう、収まらなければ残量の多い方から外す（最低 1 件）
    while sorted.len() > 1
        && (value.chars().count() > EVENT_TEXT_MAX || fallback.chars().count() > EVENT_TEXT_MAX)
    {
        sorted.pop();
        (value, fallback) = render(&sorted);
    }
    Fire {
        kind: "quota_digest",
        entity: "quota.digest".into(),
        value,
        prompt: cfg.digest_prompt.clone(),
        fallback,
        priority: cfg.priority.clone(),
        symbol_count: sorted.len(),
    }
}

fn clear_pending(st: &mut PersistState) {
    st.quota_pending.clear();
    st.quota_pending_ts = None;
}

/// 1 回の確認（枠の分）。`quiet_now` は株と同じ無音の判定。
pub fn tick(
    cfg: &QuotaConfig,
    st: &mut PersistState,
    now: f64,
    quiet_now: bool,
    snapshot: Option<&Snapshot>,
    out: &mut TickOutcome,
) {
    if !quiet_now && (!st.quota_pending.is_empty() || st.quota_pending_ts.is_some()) {
        let expired = st
            .quota_pending_ts
            .is_none_or(|ts| now - ts > DIGEST_MAX_AGE_S);
        if expired {
            out.quota_dropped_stale_digest = !st.quota_pending.is_empty();
        } else if cfg.digest && !st.quota_pending.is_empty() {
            out.fires
                .push(build_digest(cfg, &st.quota_pending, snapshot));
        }
        clear_pending(st);
        out.state_changed = true;
    }

    let Some(snap) = snapshot.filter(|s| s.quotas_fresh(now, cfg.max_age_s)) else {
        out.quota_held_count = st.quota_pending.len();
        return;
    };
    let read_at = snap.quotas_updated_at.unwrap_or(now);

    for r in &snap.quotas {
        let id = r.id();
        let pct = r.remaining_pct;
        if let Some(pos) = st.quota_fired.iter().position(|f| f.id == id) {
            let recovered = pct >= cfg.threshold_pct + cfg.rearm_margin;
            let reset_passed = st.quota_fired[pos].resets_at.is_some_and(|ra| read_at > ra);
            if recovered || reset_passed {
                st.quota_fired.remove(pos);
                st.quota_pending.retain(|p| p.id != id);
                if st.quota_pending.is_empty() {
                    st.quota_pending_ts = None;
                }
                out.quota_rearmed += 1;
                out.state_changed = true;
            } else {
                // まだ少ないまま: 夜間の保留は最新の残量に
                if quiet_now {
                    if let Some(p) = st.quota_pending.iter_mut().find(|p| p.id == id) {
                        let v = pct_int(pct);
                        if p.pct != v {
                            p.pct = v;
                            out.state_changed = true;
                        }
                        if st.quota_pending_ts != Some(now) {
                            st.quota_pending_ts = Some(now);
                            out.state_changed = true;
                        }
                    }
                }
                continue;
            }
        }

        if pct > cfg.threshold_pct {
            continue;
        }
        if quiet_now && !cfg.digest {
            // 発火済みにしない: 明けの新しい読みでまだ少なければ個別に送る
            continue;
        }
        st.quota_fired.push(QuotaFired {
            id: id.clone(),
            resets_at: r.resets_at,
        });
        if st.quota_fired.len() > FIRED_MAX {
            st.quota_fired.remove(0);
        }
        out.state_changed = true;
        if quiet_now {
            st.quota_pending.push(QuotaPending {
                id,
                pct: pct_int(pct),
            });
            st.quota_pending_ts = Some(now);
        } else {
            out.fires.push(build_low(cfg, r));
        }
    }
    out.quota_held_count = st.quota_pending.len();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::rules::Engine;
    use crate::snapshot::Quote;

    // 2026-11-13 00:00:00 JST
    const JST_DAY0: f64 = 1_794_495_600.0;

    fn jst(h: i64, m: i64) -> f64 {
        JST_DAY0 + (h * 3600 + m * 60) as f64
    }

    fn cfg(extra: &str) -> config::Config {
        config::parse(&format!(
            r#"{{"snapshot_file":"/tmp/s.json","quota":{{"enabled":true{extra}}}}}"#
        ))
        .unwrap()
    }

    fn q(source: &str, pool: &str, window: &str, pct: f64, resets_at: Option<f64>) -> QuotaReading {
        QuotaReading {
            source: source.into(),
            pool: pool.into(),
            window: window.into(),
            label: None,
            remaining_pct: pct,
            resets_at,
        }
    }

    fn snap(t: f64, quotas: Vec<QuotaReading>) -> Snapshot {
        Snapshot {
            written_at: Some(t),
            updated_at: Some(t),
            market_open: false,
            session_day: "2026-11-13".into(),
            quotes: vec![],
            quotas_updated_at: Some(t),
            quotas,
            quota_skipped: 0,
        }
    }

    fn day_cfg(extra: &str) -> config::Config {
        let mut c = cfg(extra);
        c.quiet = None;
        c.quota.enabled = true;
        c
    }

    #[test]
    fn labels_and_say() {
        assert_eq!(
            default_label("claude_code", "claude", "5h"),
            "Claudeの5時間枠"
        );
        assert_eq!(
            default_label("agy", "gemini", "week"),
            "Antigravity geminiの週枠"
        );
        assert_eq!(
            say_low("Claudeの5時間枠", 15),
            "Claudeの5時間枠が15%まで減った"
        );
        assert_eq!(pct_int(15.4), 15);
        assert_eq!(pct_int(29.6), 30);
    }

    #[test]
    fn fires_once_below_threshold_and_not_again_until_rearmed() {
        let mut eng = Engine::new(day_cfg(""), PersistState::default());
        let t1 = jst(14, 0);
        let s1 = snap(
            t1,
            vec![
                q("claude_code", "claude", "5h", 15.4, None),
                q("agy", "gemini", "week", 90.0, None),
                q("agy", "argon", "week", 30.0, None),
            ],
        );
        let o1 = eng.tick(t1, Some(&s1));
        assert_eq!(o1.fires.len(), 2);
        assert_eq!(o1.fires[0].kind, "quota_low");
        assert_eq!(o1.fires[0].entity, "quota.claude_code.claude.5h");
        assert_eq!(o1.fires[0].value, "Claudeの5時間枠 15%");
        assert_eq!(o1.fires[0].fallback, "Claudeの5時間枠が15%まで減ったよ。");
        assert_eq!(o1.fires[0].prompt, config::DEFAULT_QUOTA_PROMPT);
        assert_eq!(o1.fires[0].priority, "normal");
        // ちょうどしきい値も「少ない」
        assert_eq!(o1.fires[1].entity, "quota.agy.argon.week");
        assert!(o1.state_changed);

        // 同じ枠はさらに減っても、少し戻っても（< 30+10）繰り返さない
        for (i, p) in [5.0, 39.9, 12.0].into_iter().enumerate() {
            let t = t1 + 60.0 * (i as f64 + 1.0);
            let o = eng.tick(
                t,
                Some(&snap(t, vec![q("claude_code", "claude", "5h", p, None)])),
            );
            assert!(o.fires.is_empty(), "{p}");
            assert_eq!(o.quota_rearmed, 0);
        }
    }

    #[test]
    fn rearms_on_recovery_and_fires_again() {
        let mut eng = Engine::new(day_cfg(""), PersistState::default());
        let t = jst(10, 0);
        let low = |t: f64, p: f64| snap(t, vec![q("claude_code", "claude", "5h", p, None)]);
        assert_eq!(eng.tick(t, Some(&low(t, 20.0))).fires.len(), 1);
        // 40%（= 30 + 10）以上に戻ったら再武装（このときは送らない）
        let o = eng.tick(t + 60.0, Some(&low(t + 60.0, 40.0)));
        assert!(o.fires.is_empty());
        assert_eq!(o.quota_rearmed, 1);
        assert!(eng.state().quota_fired.is_empty());
        // 再び下がったらもう 1 回
        let o = eng.tick(t + 120.0, Some(&low(t + 120.0, 25.0)));
        assert_eq!(o.fires.len(), 1);
        assert_eq!(o.fires[0].value, "Claudeの5時間枠 25%");
        assert!(eng
            .tick(t + 180.0, Some(&low(t + 180.0, 10.0)))
            .fires
            .is_empty());
    }

    #[test]
    fn rearms_after_resets_at_with_new_reading() {
        let mut eng = Engine::new(day_cfg(""), PersistState::default());
        let t = jst(10, 0);
        let reset = t + 3600.0;
        let s =
            |t: f64, p: f64, ra: f64| snap(t, vec![q("claude_code", "claude", "5h", p, Some(ra))]);
        assert_eq!(eng.tick(t, Some(&s(t, 20.0, reset))).fires.len(), 1);
        assert_eq!(eng.state().quota_fired[0].resets_at, Some(reset));
        // 戻る時刻の前は繰り返さない
        assert!(eng
            .tick(reset - 60.0, Some(&s(reset - 60.0, 18.0, reset)))
            .fires
            .is_empty());
        // 戻る時刻を過ぎた新しい読みで再武装。まだ少なければもう 1 回
        let o = eng.tick(
            reset + 60.0,
            Some(&s(reset + 60.0, 22.0, reset + 5.0 * 3600.0)),
        );
        assert_eq!(o.quota_rearmed, 1);
        assert_eq!(o.fires.len(), 1);
        // 古い読み（更新が戻る時刻より前）を後で読んでも再武装しない
        let mut eng2 = Engine::new(day_cfg(""), PersistState::default());
        assert_eq!(eng2.tick(t, Some(&s(t, 20.0, reset))).fires.len(), 1);
        let mut old = s(t + 60.0, 20.0, reset);
        old.quotas_updated_at = Some(reset - 1.0);
        assert!(eng2.tick(reset + 100.0, Some(&old)).fires.is_empty());
    }

    #[test]
    fn stale_or_missing_quotas_updated_at_does_not_fire() {
        let mut eng = Engine::new(day_cfg(""), PersistState::default());
        let t = jst(12, 0);
        let mut stale = snap(t, vec![q("claude_code", "claude", "5h", 5.0, None)]);
        stale.quotas_updated_at = Some(t - 1801.0);
        assert!(eng.tick(t, Some(&stale)).fires.is_empty());
        let mut missing = stale.clone();
        missing.quotas_updated_at = None;
        assert!(eng.tick(t, Some(&missing)).fires.is_empty());
        // 株の written_at が古くても、枠の更新が新しければ送る（独立）
        let mut stock_stale = stale.clone();
        stock_stale.quotas_updated_at = Some(t - 1800.0);
        stock_stale.written_at = Some(t - 99_999.0);
        assert_eq!(eng.tick(t, Some(&stock_stale)).fires.len(), 1);
        assert!(eng.state().quota_fired.len() == 1);
    }

    #[test]
    fn quiet_holds_and_emits_one_digest_after_quiet() {
        let mut eng = Engine::new(cfg(""), PersistState::default());
        let t1 = jst(1, 0);
        let s1 = snap(
            t1,
            vec![
                q("claude_code", "claude", "5h", 25.0, None),
                q("agy", "gemini", "week", 12.0, None),
                q("agy", "argon", "week", 28.0, None),
                q("agy", "argon", "5h", 3.0, None),
                q("claude_code", "claude", "week", 20.0, None),
                q("claude_code", "claude", "fable", 80.0, None),
            ],
        );
        let o1 = eng.tick(t1, Some(&s1));
        assert!(o1.quiet_now);
        assert!(o1.fires.is_empty());
        assert_eq!(o1.quota_held_count, 5);
        // 無音の間に最新値へ（25 → 9）、回復した枠（28 → 45）は保留から外れる
        let t2 = jst(5, 0);
        let s2 = snap(
            t2,
            vec![
                q("claude_code", "claude", "5h", 9.0, None),
                q("agy", "argon", "week", 45.0, None),
            ],
        );
        let o2 = eng.tick(t2, Some(&s2));
        assert!(o2.fires.is_empty());
        assert_eq!(o2.quota_held_count, 4);

        // 明け（07:00）: 枠のスナップショットが無くても 1 回だけまとめ（残量の少ない順）
        let t3 = jst(7, 0);
        let o3 = eng.tick(t3, None);
        assert_eq!(o3.fires.len(), 1);
        let d = &o3.fires[0];
        assert_eq!(d.kind, "quota_digest");
        assert_eq!(d.entity, "quota.digest");
        assert_eq!(d.prompt, config::DEFAULT_QUOTA_DIGEST_PROMPT);
        assert!(
            d.value
                .starts_with("Antigravity argonの5時間枠 3%、Claudeの5時間枠 9%"),
            "{}",
            d.value
        );
        assert!(
            d.fallback.starts_with(
                "枠の残りが少ないのは、Antigravity argonの5時間枠が3%、Claudeの5時間枠が9%"
            ),
            "{}",
            d.fallback
        );
        assert!(d.fallback.ends_with("よ。"));
        assert!(d.symbol_count >= 2 && d.symbol_count <= 4);
        assert!(d.value.chars().count() <= EVENT_TEXT_MAX);
        assert!(d.fallback.chars().count() <= EVENT_TEXT_MAX);
        assert_eq!(o3.quota_held_count, 0);
        // 次の確認では重複しない。発火済みなので個別も出ない
        let t4 = t3 + 60.0;
        assert!(eng.tick(t4, Some(&s1_at(&s2, t4))).fires.is_empty());
    }

    fn s1_at(s: &Snapshot, t: f64) -> Snapshot {
        let mut s = s.clone();
        s.quotas_updated_at = Some(t);
        s
    }

    #[test]
    fn digest_uses_snapshot_labels_and_four_items_at_most() {
        let mut c = cfg("");
        c.quota.digest_fallback = "{value}".into();
        let mut eng = Engine::new(c, PersistState::default());
        let t1 = jst(2, 0);
        let mut r = q("agy", "gemini", "week", 0.0, None);
        r.label = Some("通常 週".into());
        let quotas = vec![
            r,
            q("agy", "a", "w", 1.0, None),
            q("agy", "b", "w", 2.0, None),
            q("agy", "c", "w", 3.0, None),
            q("agy", "d", "w", 4.0, None),
        ];
        assert!(eng
            .tick(t1, Some(&snap(t1, quotas.clone())))
            .fires
            .is_empty());
        let t2 = jst(7, 30);
        let o = eng.tick(t2, Some(&snap(t2, quotas)));
        assert_eq!(o.fires.len(), 1);
        assert_eq!(o.fires[0].symbol_count, 4);
        assert_eq!(
            o.fires[0].value,
            "通常 週 0%、Antigravity aのw枠 1%、Antigravity bのw枠 2%、Antigravity cのw枠 3%"
        );
    }

    #[test]
    fn digest_false_sends_individually_after_quiet() {
        let mut eng = Engine::new(cfg(r#","digest":false"#), PersistState::default());
        let t1 = jst(23, 0);
        let s = |t: f64| snap(t, vec![q("claude_code", "claude", "5h", 15.0, None)]);
        let o1 = eng.tick(t1, Some(&s(t1)));
        assert!(o1.fires.is_empty());
        assert_eq!(o1.quota_held_count, 0);
        assert!(eng.state().quota_fired.is_empty());
        let t2 = jst(7, 0) + 86_400.0;
        let o2 = eng.tick(t2, Some(&s(t2)));
        assert_eq!(o2.fires.len(), 1);
        assert_eq!(o2.fires[0].kind, "quota_low");
        assert!(eng.tick(t2 + 60.0, Some(&s(t2 + 60.0))).fires.is_empty());
    }

    #[test]
    fn stale_pending_digest_is_dropped() {
        let mut eng = Engine::new(cfg(""), PersistState::default());
        let t1 = jst(1, 0);
        let s = snap(t1, vec![q("claude_code", "claude", "5h", 15.0, None)]);
        assert!(eng.tick(t1, Some(&s)).fires.is_empty());
        let o = eng.tick(t1 + DIGEST_MAX_AGE_S + 1.0, None);
        assert!(o.fires.is_empty());
        assert!(o.quota_dropped_stale_digest);
        assert_eq!(o.quota_held_count, 0);
    }

    #[test]
    fn disabled_quota_changes_nothing_bit_for_bit() {
        // 枠の鍵ありのスナップショットと無いものとで、株の判定・状態が同じ
        let mut off = config::parse(r#"{"snapshot_file":"/tmp/s.json"}"#).unwrap();
        off.quiet = None;
        let mut with_q = Engine::new(off.clone(), PersistState::default());
        let mut without_q = Engine::new(off, PersistState::default());
        for (i, t) in [jst(14, 0), jst(14, 5), jst(23, 0), jst(31, 0)]
            .into_iter()
            .enumerate()
        {
            let mut s = snap(t, vec![q("claude_code", "claude", "5h", 1.0, None)]);
            s.market_open = true;
            s.quotes = vec![Quote {
                symbol: "NVDA".into(),
                change_pct: Some(3.0 + i as f64),
            }];
            let mut plain = s.clone();
            plain.quotas.clear();
            plain.quotas_updated_at = None;
            let a = with_q.tick(t, Some(&s));
            let b = without_q.tick(t, Some(&plain));
            assert_eq!(a, b);
            assert!(a.fires.iter().all(|f| !f.kind.starts_with("quota_")));
            assert_eq!(with_q.state(), without_q.state());
            assert_eq!(
                crate::state::render(with_q.state()),
                crate::state::render(without_q.state())
            );
        }
        assert!(with_q.state().quota_fired.is_empty());
    }
}
