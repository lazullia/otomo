//! 時刻を外から渡すための小さな継ぎ目。切り替えの部分は時刻をミリ秒の数で受け取るだけで、
//! 自分で時計を読まない。テストでは `ManualClock` を進めるだけで、実際には待たない。

use std::time::Instant;

pub trait Clock {
    /// 始まりからのミリ秒。減らないこと。
    fn now_ms(&self) -> u64;
}

/// テスト用の手で進める時計。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ManualClock {
    now: u64,
}

impl ManualClock {
    pub fn new(start_ms: u64) -> Self {
        Self { now: start_ms }
    }

    /// 進める（桁あふれは上限で止める）。
    pub fn advance(&mut self, ms: u64) {
        self.now = self.now.saturating_add(ms);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.now
    }
}

/// std の `Instant` を使う時計（表示の部品とつなぐときの例。テストでは使わない）。
#[derive(Debug, Clone, Copy)]
pub struct MonotonicClock {
    start: Instant,
}

impl MonotonicClock {
    pub fn start() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Clock for MonotonicClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_advances_and_saturates() {
        let mut c = ManualClock::new(10);
        c.advance(5);
        assert_eq!(c.now_ms(), 15);
        c.advance(u64::MAX);
        assert_eq!(c.now_ms(), u64::MAX);
    }

    #[test]
    fn monotonic_clock_does_not_go_back() {
        let c = MonotonicClock::start();
        let a = c.now_ms();
        let b = c.now_ms();
        assert!(b >= a);
    }
}
