//! r154: 株の値動き判定の純粋ロジック（時刻・スナップショットを外から渡す）。
use crate::config::Config;
use crate::snapshot::Snapshot;
use crate::state::{PendingEntry, PersistState};
use desk_companion_bridge::Event;

pub const DIGEST_MAX_SYMBOLS: usize = 4;
pub const DIGEST_MAX_AGE_S: f64 = 12.0 * 3600.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Fire {
    pub kind: &'static str,
    pub entity: String,
    pub value: String,
    pub prompt: String,
    pub fallback: String,
    pub priority: String,
    pub symbol_count: usize,
}

impl Fire {
    pub fn event(&self) -> Event<'_> {
        Event {
            kind: self.kind,
            entity: &self.entity,
            value: &self.value,
            prompt: &self.prompt,
            fallback: &self.fallback,
            priority: &self.priority,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TickOutcome {
    pub fires: Vec<Fire>,
    pub dropped_stale_digest: bool,
    pub state_changed: bool,
    pub quiet_now: bool,
    pub held_count: usize,
    /// r157: 枠の保留まとめを 12 時間超で捨てた
    pub quota_dropped_stale_digest: bool,
    /// r157: 保留中の枠の件数
    pub quota_held_count: usize,
    /// r157: 再武装した枠の件数
    pub quota_rearmed: usize,
}

/// ASCII の符号つき・小数 1 桁（例: `+3.8%` / `-3.5%`）。`-0.0%` は `+0.0%` に揃える。
/// 声で読みやすい言い方（例: `NVDAが3.8%上がった` / `TSLAが3.5%下がった`）。決めた言い方の `{say}` に入れる
pub fn say_move(symbol: &str, pct: f64) -> String {
    let p = fmt_pct(pct);
    let abs = p.trim_start_matches(['+', '-']);
    let dir = if p.starts_with('-') { "下がった" } else { "上がった" };
    format!("{symbol}が{abs}{dir}")
}

pub fn fmt_pct(pct: f64) -> String {
    let rounded = (pct * 10.0).round() / 10.0;
    let val = if rounded.abs() < 0.05 { 0.0 } else { rounded };
    format!("{val:+.1}%")
}

#[derive(Debug, Clone)]
pub struct Engine {
    cfg: Config,
    state: PersistState,
}

impl Engine {
    pub fn new(cfg: Config, state: PersistState) -> Self {
        Self { cfg, state }
    }

    pub fn state(&self) -> &PersistState {
        &self.state
    }

    fn allowed(&self, symbol: &str) -> bool {
        match &self.cfg.symbols {
            None => true,
            Some(list) => list.iter().any(|s| s == symbol),
        }
    }

    fn build_digest(&self) -> Fire {
        let mut sorted = self.state.pending.clone();
        sorted.sort_by(|a, b| {
            b.change_pct
                .abs()
                .total_cmp(&a.change_pct.abs())
                .then_with(|| a.symbol.cmp(&b.symbol))
        });
        sorted.truncate(DIGEST_MAX_SYMBOLS);
        let value = sorted
            .iter()
            .map(|e| format!("{} {}", e.symbol, fmt_pct(e.change_pct)))
            .collect::<Vec<_>>()
            .join("、");
        // r154: 決めた言い方は声で読むので `{say}`（「NVDAが4.1%上がって、TSLAが3.5%下がった」）も使える
        let say = sorted
            .iter()
            .map(|e| say_move(&e.symbol, e.change_pct))
            .collect::<Vec<_>>()
            .join("、")
            .replace("た、", "て、");
        let fallback = self
            .cfg
            .digest_fallback
            .replace("{value}", &value)
            .replace("{say}", &say);
        Fire {
            kind: "stock_digest",
            entity: "ticker.digest".into(),
            value,
            prompt: self.cfg.digest_prompt.clone(),
            fallback,
            priority: self.cfg.priority.clone(),
            symbol_count: sorted.len(),
        }
    }

    fn build_move(&self, symbol: &str, pct: f64) -> Fire {
        let value = format!("{symbol} {}", fmt_pct(pct));
        let fallback = self
            .cfg
            .fallback
            .replace("{value}", &value)
            .replace("{say}", &say_move(symbol, pct));
        Fire {
            kind: "stock_move",
            entity: format!("ticker.{symbol}"),
            value,
            prompt: self.cfg.prompt.clone(),
            fallback,
            priority: self.cfg.priority.clone(),
            symbol_count: 1,
        }
    }

    fn clear_pending(&mut self) {
        self.state.pending.clear();
        self.state.pending_ts = None;
        self.state.pending_day = None;
    }

    /// 1 回の確認を進める。
    /// - 無音が明けていて保留のまとめがあれば、市場が開いているかに関わらず先に判定する（12 時間超なら破棄）。
    /// - スナップショットが `market_open == true` かつ鮮度内なら、しきい値以上の銘柄を 1 日 1 回だけ発火（夜間は保留）。
    pub fn tick(&mut self, now: f64, snapshot: Option<&Snapshot>) -> TickOutcome {
        let quiet_now = self
            .cfg
            .quiet
            .is_some_and(|q| q.is_quiet(now, self.cfg.utc_offset_min));
        let mut out = TickOutcome {
            quiet_now,
            ..TickOutcome::default()
        };

        if !quiet_now && !self.state.pending.is_empty() {
            let expired = self
                .state
                .pending_ts
                .is_none_or(|ts| now - ts > DIGEST_MAX_AGE_S);
            if expired {
                self.clear_pending();
                out.dropped_stale_digest = true;
                out.state_changed = true;
            } else {
                if self.cfg.digest {
                    out.fires.push(self.build_digest());
                }
                self.clear_pending();
                out.state_changed = true;
            }
        }

        if let Some(snap) = snapshot {
            if self.state.session_day.as_deref() != Some(snap.session_day.as_str()) {
                self.state.session_day = Some(snap.session_day.clone());
                self.state.fired.clear();
                out.state_changed = true;
            }

            if snap.market_open && snap.is_fresh(now, self.cfg.max_age_s) {
                for q in &snap.quotes {
                    if !self.allowed(&q.symbol) {
                        continue;
                    }
                    let Some(pct) = q.change_pct.filter(|p| p.is_finite()) else {
                        continue;
                    };

                    if quiet_now
                        && self.cfg.digest
                        && self.state.pending_day.as_deref() == Some(snap.session_day.as_str())
                    {
                        if let Some(entry) =
                            self.state.pending.iter_mut().find(|e| e.symbol == q.symbol)
                        {
                            if (entry.change_pct - pct).abs() > f64::EPSILON {
                                entry.change_pct = pct;
                                out.state_changed = true;
                            }
                            if self.state.pending_ts != Some(now) {
                                self.state.pending_ts = Some(now);
                                out.state_changed = true;
                            }
                            continue;
                        }
                    }

                    if self.state.fired.iter().any(|s| s == &q.symbol) {
                        continue;
                    }
                    if pct.abs() < self.cfg.threshold_pct {
                        continue;
                    }

                    self.state.fired.push(q.symbol.clone());
                    out.state_changed = true;

                    if quiet_now {
                        if self.cfg.digest {
                            if self.state.pending_day.as_deref() != Some(snap.session_day.as_str())
                            {
                                self.state.pending.clear();
                                self.state.pending_day = Some(snap.session_day.clone());
                            }
                            self.state.pending.push(PendingEntry {
                                symbol: q.symbol.clone(),
                                change_pct: pct,
                            });
                            self.state.pending_ts = Some(now);
                        }
                    } else {
                        out.fires.push(self.build_move(&q.symbol, pct));
                    }
                }
            }
        }

        out.held_count = self.state.pending.len();

        // r157: AI の利用枠（既定オフ。オフなら一切見ない）
        if self.cfg.quota.enabled {
            crate::quota::tick(
                &self.cfg.quota,
                &mut self.state,
                now,
                quiet_now,
                snapshot,
                &mut out,
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::snapshot::Quote;

    fn base_cfg() -> Config {
        config::parse(r#"{"snapshot_file":"/tmp/s.json"}"#).unwrap()
    }

    fn snap(ts: f64, open: bool, day: &str, quotes: Vec<(&str, Option<f64>)>) -> Snapshot {
        Snapshot {
            written_at: Some(ts),
            updated_at: Some(ts),
            market_open: open,
            session_day: day.into(),
            quotes: quotes
                .into_iter()
                .map(|(s, p)| Quote {
                    symbol: s.into(),
                    change_pct: p,
                })
                .collect(),
            quotas_updated_at: None,
            quotas: vec![],
            quota_skipped: 0,
        }
    }

    // 2026-11-13 00:00:00 JST (= 2026-11-12 15:00:00 UTC)
    const JST_DAY0: f64 = 1_794_495_600.0;

    fn jst(h: i64, m: i64) -> f64 {
        JST_DAY0 + (h * 3600 + m * 60) as f64
    }

    #[test]
    fn say_move_reads_direction() {
        assert_eq!(say_move("NVDA", 3.84), "NVDAが3.8%上がった");
        assert_eq!(say_move("TSLA", -3.46), "TSLAが3.5%下がった");
    }

    #[test]
    fn threshold_and_once_per_day_outside_quiet() {
        let mut cfg = base_cfg();
        cfg.quiet = None;
        let mut eng = Engine::new(cfg, PersistState::default());

        let t1 = jst(14, 0);
        let s1 = snap(
            t1,
            true,
            "2026-11-13",
            vec![("NVDA", Some(3.77)), ("AAPL", Some(2.99)), ("MSFT", None)],
        );
        let o1 = eng.tick(t1, Some(&s1));
        assert_eq!(o1.fires.len(), 1);
        assert_eq!(o1.fires[0].kind, "stock_move");
        assert_eq!(o1.fires[0].entity, "ticker.NVDA");
        assert_eq!(o1.fires[0].value, "NVDA +3.8%");
        assert_eq!(o1.fires[0].fallback, "NVDAが3.8%上がったよ。大きく動いてるね。");

        // 同じ日は逆向きに大きく動いても再発火しない
        let t2 = jst(14, 5);
        let s2 = snap(
            t2,
            true,
            "2026-11-13",
            vec![("NVDA", Some(-5.2)), ("TSLA", Some(-3.0))],
        );
        let o2 = eng.tick(t2, Some(&s2));
        assert_eq!(o2.fires.len(), 1);
        assert_eq!(o2.fires[0].entity, "ticker.TSLA");
        assert_eq!(o2.fires[0].value, "TSLA -3.0%");

        // 新しい session_day でリセットされる
        let t3 = t2 + 86_400.0;
        let s3 = snap(t3, true, "2026-11-14", vec![("NVDA", Some(3.1))]);
        let o3 = eng.tick(t3, Some(&s3));
        assert_eq!(o3.fires.len(), 1);
        assert_eq!(o3.fires[0].value, "NVDA +3.1%");
    }

    #[test]
    fn closed_or_stale_snapshots_do_not_fire() {
        let mut cfg = base_cfg();
        cfg.quiet = None;
        let mut eng = Engine::new(cfg, PersistState::default());

        let t = jst(12, 0);
        let closed = snap(t, false, "2026-11-13", vec![("NVDA", Some(5.0))]);
        assert!(eng.tick(t, Some(&closed)).fires.is_empty());

        let stale = snap(t - 901.0, true, "2026-11-13", vec![("NVDA", Some(5.0))]);
        assert!(eng.tick(t, Some(&stale)).fires.is_empty());

        // updated_at が古いと弾かれる
        let mut stale_updated = snap(t, true, "2026-11-13", vec![("NVDA", Some(5.0))]);
        stale_updated.updated_at = Some(t - 901.0);
        assert!(eng.tick(t, Some(&stale_updated)).fires.is_empty());
    }

    #[test]
    fn quiet_holds_updates_latest_and_emits_sorted_top4_digest_after_quiet() {
        let mut eng = Engine::new(base_cfg(), PersistState::default());

        // 01:00 JST (静かな時間)
        let t1 = jst(1, 0);
        let s1 = snap(
            t1,
            true,
            "2026-11-13",
            vec![
                ("NVDA", Some(3.2)),
                ("TSLA", Some(-3.5)),
                ("AAPL", Some(3.1)),
                ("AMD", Some(5.0)),
                ("META", Some(-4.0)),
            ],
        );
        let o1 = eng.tick(t1, Some(&s1));
        assert!(o1.quiet_now);
        assert!(o1.fires.is_empty());
        assert_eq!(o1.held_count, 5);

        // 05:30 JST (まだ静かな時間): NVDA の最新値を更新
        let t2 = jst(5, 30);
        let s2 = snap(
            t2,
            true,
            "2026-11-13",
            vec![("NVDA", Some(4.1)), ("TSLA", Some(-3.5))],
        );
        let o2 = eng.tick(t2, Some(&s2));
        assert!(o2.fires.is_empty());

        // 07:00 JST (無音明け、市場は閉まっている): |move| の大きい順に最大 4 件を 1 通で送る
        let t3 = jst(7, 0);
        let closed = snap(t3, false, "2026-11-13", vec![]);
        let o3 = eng.tick(t3, Some(&closed));
        assert!(!o3.quiet_now);
        assert_eq!(o3.fires.len(), 1);
        assert_eq!(o3.fires[0].kind, "stock_digest");
        assert_eq!(o3.fires[0].entity, "ticker.digest");
        assert_eq!(
            o3.fires[0].value,
            "AMD +5.0%、NVDA +4.1%、META -4.0%、TSLA -3.5%"
        );
        assert_eq!(
            o3.fires[0].fallback,
            "昨夜の株は、AMDが5.0%上がって、NVDAが4.1%上がって、METAが4.0%下がって、TSLAが3.5%下がったよ。"
        );
        assert_eq!(o3.held_count, 0);

        // 次の poll では重複しない
        let o4 = eng.tick(t3 + 60.0, Some(&closed));
        assert!(o4.fires.is_empty());
    }

    #[test]
    fn pending_digest_is_dropped_when_older_than_12h() {
        let mut eng = Engine::new(base_cfg(), PersistState::default());

        let t1 = jst(1, 0);
        let s1 = snap(t1, true, "2026-11-13", vec![("NVDA", Some(4.0))]);
        assert!(eng.tick(t1, Some(&s1)).fires.is_empty());

        // 12 時間 + 1 秒後（例: 13:01 JST、無音外）に初めて起きても破棄する
        let t_late = t1 + 12.0 * 3600.0 + 1.0;
        let out = eng.tick(t_late, None);
        assert!(out.fires.is_empty());
        assert!(out.dropped_stale_digest);
        assert_eq!(out.held_count, 0);
    }

    #[test]
    fn allow_list_filters_symbols() {
        let mut cfg = base_cfg();
        cfg.quiet = None;
        cfg.symbols = Some(vec!["NVDA".into()]);
        let mut eng = Engine::new(cfg, PersistState::default());

        let t = jst(12, 0);
        let s = snap(
            t,
            true,
            "2026-11-13",
            vec![("TSLA", Some(8.0)), ("NVDA", Some(3.5))],
        );
        let out = eng.tick(t, Some(&s));
        assert_eq!(out.fires.len(), 1);
        assert_eq!(out.fires[0].entity, "ticker.NVDA");
    }
}
