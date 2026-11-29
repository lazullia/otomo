//! 記憶の整理（日次要約・dream・tidy・週月ロールアップ）のガード（`--memory-guard`、既定オフ）。
//!
//! 避ける時間帯・開始前の余裕・モデル作業中の印ファイル・空きメモリ不足を見て、
//! 新しい整理の開始を控え、走っている整理を止める。

use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use crate::ext::QuietSpan;

/// 既定の避ける時間帯（01:00-06:00、分）
pub const DEFAULT_AVOID_START_MIN: u32 = 60;
pub const DEFAULT_AVOID_END_MIN: u32 = 6 * 60;
/// 既定の開始前の余裕（分）
pub const DEFAULT_MARGIN_MIN: u32 = 30;
/// 既定の作業印ファイルを新鮮とみなす長さ（分）
pub const DEFAULT_BUSY_STALE_MIN: u32 = 10;

const DAY_MIN: u32 = 24 * 60;
/// 作業印ファイルの中身を unix 秒として受け入れる下限（2000-01-01T00:00:00Z）
const MIN_PLAUSIBLE_UNIX_S: i64 = 946_684_800;

/// 既定の避ける時間帯（01:00-06:00）
pub fn default_avoid_span() -> QuietSpan {
    QuietSpan {
        start_min: DEFAULT_AVOID_START_MIN,
        end_min: DEFAULT_AVOID_END_MIN,
    }
}

/// 時間帯を `HH:MM-HH:MM` で書く
pub fn format_span(sp: QuietSpan) -> String {
    format!(
        "{:02}:{:02}-{:02}:{:02}",
        sp.start_min / 60,
        sp.start_min % 60,
        sp.end_min / 60,
        sp.end_min % 60
    )
}

/// 記憶のガードの設定
#[derive(Debug, Clone, PartialEq)]
pub struct GuardCfg {
    pub avoid: Vec<QuietSpan>,
    /// `None` なら開始前の余裕を見ない
    pub margin_min: Option<u32>,
    pub busy_file: Option<PathBuf>,
    /// `None` なら作業印ファイルがあれば古さに関係なく作業中とみなす
    pub busy_stale_min: Option<u32>,
    pub min_free_pct: u32,
    pub min_free_mb: u64,
}

/// 整理を控える／止める理由
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    Window,
    Margin,
    Busy,
    LowMemory,
}

impl Block {
    /// 記録に出す短い日本語の理由
    pub fn label(self) -> &'static str {
        match self {
            Self::Window => "避ける時間帯",
            Self::Margin => "避ける時間帯の直前",
            Self::Busy => "モデル作業中",
            Self::LowMemory => "空きメモリ不足",
        }
    }
}

/// 記憶の整理のガード。時計とメモリ確認は試験で差し替えられる
pub struct Guard {
    cfg: GuardCfg,
    offset_s: i64,
    clock: Box<dyn Fn() -> i64 + Send>,
    mem_probe: Box<dyn Fn() -> bool + Send>,
    mem_cache: Option<(i64, bool)>,
    last_logged: Option<Block>,
}

impl Guard {
    pub fn new(cfg: GuardCfg, offset_s: i64) -> Self {
        let (pct, mb) = (cfg.min_free_pct, cfg.min_free_mb);
        Self {
            cfg,
            offset_s,
            clock: Box::new(super::unix_now),
            mem_probe: Box::new(move || desk_companion_shiori::memory_is_tight(pct, mb)),
            mem_cache: None,
            last_logged: None,
        }
    }

    pub fn with_clock(mut self, f: impl Fn() -> i64 + Send + 'static) -> Self {
        self.clock = Box::new(f);
        self
    }

    pub fn with_mem_probe(mut self, f: impl Fn() -> bool + Send + 'static) -> Self {
        self.mem_probe = Box::new(f);
        self.mem_cache = None;
        self
    }

    pub fn now(&self) -> i64 {
        (self.clock)()
    }

    /// 新しい整理を始めない理由（Window → Margin → Busy → LowMemory の順）
    pub fn start_block(&mut self, now: i64) -> Option<Block> {
        self.check(now, true)
    }

    /// 走っている整理を止める理由（Margin は見ない）
    pub fn stop_block(&mut self, now: i64) -> Option<Block> {
        self.check(now, false)
    }

    /// 控えの状態が変わったときだけ記録の 1 行を返す
    pub fn note_change(&mut self, block: Option<Block>) -> Option<String> {
        if block == self.last_logged {
            return None;
        }
        let prev = self.last_logged;
        self.last_logged = block;
        match block {
            Some(b) => Some(format!(
                "記憶: {}のため整理の開始を控える（--memory-guard）",
                b.label()
            )),
            None => prev.map(|p| {
                format!(
                    "記憶: {}が解けたので整理を再開できる（--memory-guard）",
                    p.label()
                )
            }),
        }
    }

    /// 起動時の記録に出す概要（1 行分）
    pub fn describe(&self) -> String {
        let windows = if self.cfg.avoid.is_empty() {
            "なし".to_string()
        } else {
            self.cfg
                .avoid
                .iter()
                .map(|sp| format_span(*sp))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let margin = self
            .cfg
            .margin_min
            .map(|m| format!("{m} 分"))
            .unwrap_or_else(|| "なし".to_string());
        let busy = if self.cfg.busy_file.is_some() {
            "あり"
        } else {
            "なし"
        };
        let stale = self
            .cfg
            .busy_stale_min
            .map(|m| format!("{m} 分"))
            .unwrap_or_else(|| "期限なし".to_string());
        let mem = if self.cfg.min_free_mb > 0 {
            format!("{}%・{} MB", self.cfg.min_free_pct, self.cfg.min_free_mb)
        } else {
            format!("{}%", self.cfg.min_free_pct)
        };
        format!(
            "避ける時間 {windows}、開始前の余裕 {margin}、作業印ファイル {busy}（古さ {stale}）、空きメモリ下限 {mem}"
        )
    }

    fn check(&mut self, now: i64, check_margin: bool) -> Option<Block> {
        let min_of_day = ((now + self.offset_s).rem_euclid(86_400) / 60) as u32;
        if self.in_window(min_of_day) {
            return Some(Block::Window);
        }
        if check_margin && self.in_margin(min_of_day) {
            return Some(Block::Margin);
        }
        if self.is_busy(now) {
            return Some(Block::Busy);
        }
        if self.is_low_memory(now) {
            return Some(Block::LowMemory);
        }
        None
    }

    fn in_window(&self, min_of_day: u32) -> bool {
        self.cfg.avoid.iter().any(|sp| sp.contains(min_of_day))
    }

    fn in_margin(&self, min_of_day: u32) -> bool {
        let Some(margin) = self.cfg.margin_min else {
            return false;
        };
        self.cfg.avoid.iter().any(|sp| {
            if sp.start_min == sp.end_min {
                return false;
            }
            let until = (sp.start_min + DAY_MIN - min_of_day) % DAY_MIN;
            until < margin
        })
    }

    fn is_busy(&self, now: i64) -> bool {
        let Some(path) = self.cfg.busy_file.as_deref() else {
            return false;
        };
        let meta = match std::fs::metadata(path) {
            Ok(m) => Some(m),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            Err(_) => None,
        };
        let Some(stale_min) = self.cfg.busy_stale_min else {
            return true;
        };
        let ts = match std::fs::read_to_string(path) {
            // もっともらしい unix 秒（2000-01-01 以降かつ now + 1 日以内）だけ時刻として使う
            Ok(s) => s
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|&t| t >= MIN_PLAUSIBLE_UNIX_S && t <= now.saturating_add(86_400)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
            Err(_) => None,
        }
        .or_else(|| {
            meta.and_then(|m| m.modified().ok())
                .and_then(|mt| mt.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
        });
        match ts {
            Some(t) => now.saturating_sub(t) < i64::from(stale_min).saturating_mul(60),
            None => true,
        }
    }

    fn is_low_memory(&mut self, now: i64) -> bool {
        if let Some((at, tight)) = self.mem_cache {
            if now >= at && now - at < super::BEAT_S {
                return tight;
            }
        }
        let tight = (self.mem_probe)();
        self.mem_cache = Some((now, tight));
        tight
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dc-guard-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn unix_hm(day: &str, h: u32, m: u32, offset_s: i64) -> i64 {
        super::super::day_number(day).unwrap() * 86_400 - offset_s + i64::from(h * 60 + m) * 60
    }

    fn base_cfg(avoid: Vec<QuietSpan>, margin_min: Option<u32>) -> GuardCfg {
        GuardCfg {
            avoid,
            margin_min,
            busy_file: None,
            busy_stale_min: None,
            min_free_pct: 10,
            min_free_mb: 0,
        }
    }

    #[test]
    fn window_including_midnight_and_offset() {
        let off = 9 * 3600;
        let mut g = Guard::new(
            base_cfg(
                vec![
                    QuietSpan::parse("01:00-06:00").unwrap(),
                    QuietSpan::parse("23:30-00:30").unwrap(),
                    QuietSpan::parse("12:00-12:00").unwrap(),
                ],
                None,
            ),
            off,
        )
        .with_mem_probe(|| false);

        assert_eq!(
            g.start_block(unix_hm("2026-11-05", 1, 0, off)),
            Some(Block::Window)
        );
        assert_eq!(
            g.start_block(unix_hm("2026-11-05", 5, 59, off)),
            Some(Block::Window)
        );
        assert_eq!(g.start_block(unix_hm("2026-11-05", 6, 0, off)), None);
        assert_eq!(
            g.start_block(unix_hm("2026-11-05", 23, 30, off)),
            Some(Block::Window)
        );
        assert_eq!(
            g.start_block(unix_hm("2026-11-06", 0, 15, off)),
            Some(Block::Window)
        );
        assert_eq!(g.start_block(unix_hm("2026-11-06", 0, 30, off)), None);
        // start == end の空スパンは無視される
        assert_eq!(g.start_block(unix_hm("2026-11-05", 12, 0, off)), None);
    }

    #[test]
    fn margin_including_midnight_and_stop_ignores_margin() {
        let off = 9 * 3600;
        let mut g = Guard::new(
            base_cfg(
                vec![
                    QuietSpan::parse("00:10-03:00").unwrap(),
                    QuietSpan::parse("14:00-15:00").unwrap(),
                    QuietSpan::parse("10:00-10:00").unwrap(),
                ],
                Some(20),
            ),
            off,
        )
        .with_mem_probe(|| false);

        // 23:45 → 00:10 まで 25 分（余裕 20 分の外）
        assert_eq!(g.start_block(unix_hm("2026-11-05", 23, 45, off)), None);
        // 23:50 → 00:10 までちょうど 20 分（< 20 でないので可）
        assert_eq!(g.start_block(unix_hm("2026-11-05", 23, 50, off)), None);
        // 23:51 → 00:10 まで 19 分（日をまたいで余裕内）
        let t_margin = unix_hm("2026-11-05", 23, 51, off);
        assert_eq!(g.start_block(t_margin), Some(Block::Margin));
        // stop_block は Margin を無視する
        assert_eq!(g.stop_block(t_margin), None);
        // 13:45 → 14:00 まで 15 分
        assert_eq!(
            g.start_block(unix_hm("2026-11-05", 13, 45, off)),
            Some(Block::Margin)
        );
        assert_eq!(g.stop_block(unix_hm("2026-11-05", 13, 45, off)), None);
        // start == end の空スパンは余裕でも無視される
        assert_eq!(g.start_block(unix_hm("2026-11-05", 9, 50, off)), None);
    }

    #[test]
    fn busy_file_fresh_stale_missing_and_mtime_fallback() {
        let d = tmp("busy");
        let p = d.join("model.busy");
        let t0 = unix_hm("2026-11-05", 12, 0, 0);

        let mut g = Guard::new(
            GuardCfg {
                avoid: Vec::new(),
                margin_min: None,
                busy_file: Some(p.clone()),
                busy_stale_min: Some(5),
                min_free_pct: 10,
                min_free_mb: 0,
            },
            0,
        )
        .with_mem_probe(|| false);

        // ファイル無し → 許可
        assert_eq!(g.start_block(t0), None);
        assert_eq!(g.stop_block(t0), None);

        // 新鮮（60 秒前 < 5 分）→ Busy
        fs::write(&p, format!("{}\n", t0 - 60)).unwrap();
        assert_eq!(g.start_block(t0), Some(Block::Busy));
        assert_eq!(g.stop_block(t0), Some(Block::Busy));

        // 期限切れ（300 秒前 >= 5 分）→ 許可
        fs::write(&p, format!("{}\n", t0 - 300)).unwrap();
        assert_eq!(g.start_block(t0), None);
        assert_eq!(g.stop_block(t0), None);

        // 中身が数値でない → mtime にフォールバック
        fs::write(&p, "not-a-timestamp\n").unwrap();
        let real_now = super::super::unix_now();
        assert_eq!(g.start_block(real_now + 30), Some(Block::Busy));
        assert_eq!(g.start_block(real_now + 600), None);

        // busy_stale_min = None → 古さに関係なく存在すれば Busy
        let mut g_forever = Guard::new(
            GuardCfg {
                avoid: Vec::new(),
                margin_min: None,
                busy_file: Some(p.clone()),
                busy_stale_min: None,
                min_free_pct: 10,
                min_free_mb: 0,
            },
            0,
        )
        .with_mem_probe(|| false);
        fs::write(&p, "1\n").unwrap();
        assert_eq!(g_forever.start_block(t0), Some(Block::Busy));
        assert_eq!(g_forever.stop_block(t0), Some(Block::Busy));

        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn busy_file_implausible_timestamp_falls_back_to_mtime() {
        let d = tmp("busy-implausible");
        let p = d.join("model.busy");
        let t0 = unix_hm("2026-11-05", 12, 0, 0);

        let mut g = Guard::new(
            GuardCfg {
                avoid: Vec::new(),
                margin_min: None,
                busy_file: Some(p.clone()),
                busy_stale_min: Some(5),
                min_free_pct: 10,
                min_free_mb: 0,
            },
            0,
        )
        .with_mem_probe(|| false);

        // あり得ない数値は mtime（作ったばかり＝新鮮）にフォールバックする
        let real_now = super::super::unix_now();
        let implausible = [
            "1".to_string(),
            "0".to_string(),
            "-5".to_string(),
            (real_now * 1000).to_string(),
            (real_now + 10 * 86_400).to_string(),
        ];
        for raw in &implausible {
            fs::write(&p, format!("{raw}\n")).unwrap();
            let now = super::super::unix_now();
            assert_eq!(
                g.start_block(now + 30),
                Some(Block::Busy),
                "あり得ない数値 {raw} は mtime に落ちて Busy"
            );
            assert_eq!(
                g.stop_block(now + 30),
                Some(Block::Busy),
                "あり得ない数値 {raw} は stop_block でも Busy"
            );
            assert_eq!(
                g.start_block(now + 600),
                None,
                "あり得ない数値 {raw} は mtime が古くなれば許可"
            );
            assert_eq!(
                g.stop_block(now + 600),
                None,
                "あり得ない数値 {raw} は stop_block でも許可"
            );
        }

        // もっともらしい値は今までどおり
        fs::write(&p, format!("{}\n", t0 - 60)).unwrap();
        assert_eq!(g.start_block(t0), Some(Block::Busy));
        assert_eq!(g.stop_block(t0), Some(Block::Busy));

        fs::write(&p, format!("{}\n", t0 - 300)).unwrap();
        assert_eq!(g.start_block(t0), None);
        assert_eq!(g.stop_block(t0), None);

        // busy_stale_min = None の動きは変えない
        let mut g_forever = Guard::new(
            GuardCfg {
                avoid: Vec::new(),
                margin_min: None,
                busy_file: Some(p.clone()),
                busy_stale_min: None,
                min_free_pct: 10,
                min_free_mb: 0,
            },
            0,
        )
        .with_mem_probe(|| false);
        fs::write(&p, "1\n").unwrap();
        assert_eq!(g_forever.start_block(t0), Some(Block::Busy));
        assert_eq!(g_forever.stop_block(t0), Some(Block::Busy));

        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn low_memory_probe_and_cache() {
        let tight = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicUsize::new(0));
        let t_flag = tight.clone();
        let c_cnt = calls.clone();
        let mut g = Guard::new(base_cfg(Vec::new(), None), 0).with_mem_probe(move || {
            c_cnt.fetch_add(1, Ordering::SeqCst);
            t_flag.load(Ordering::SeqCst)
        });

        let t0 = unix_hm("2026-11-05", 12, 0, 0);
        assert_eq!(g.start_block(t0), Some(Block::LowMemory));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // BEAT_S 未満はキャッシュを使う
        tight.store(false, Ordering::SeqCst);
        assert_eq!(
            g.start_block(t0 + super::super::BEAT_S - 1),
            Some(Block::LowMemory)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // BEAT_S 経過で再確認する
        assert_eq!(g.start_block(t0 + super::super::BEAT_S), None);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn note_change_logs_only_on_transitions() {
        let mut g = Guard::new(base_cfg(Vec::new(), None), 0).with_mem_probe(|| false);
        assert!(g.note_change(None).is_none());
        let n1 = g.note_change(Some(Block::Window)).unwrap();
        assert!(n1.contains(Block::Window.label()));
        assert!(g.note_change(Some(Block::Window)).is_none());
        let n2 = g.note_change(Some(Block::Busy)).unwrap();
        assert!(n2.contains(Block::Busy.label()));
        let n3 = g.note_change(None).unwrap();
        assert!(n3.contains("再開"));
        assert!(g.note_change(None).is_none());
    }
}
