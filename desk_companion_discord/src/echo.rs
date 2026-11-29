//! `--echo`: companion なしで、オーナーが話した声を、話し終えたら（0.8 秒黙ったら）そのまま返す。
//! トークン・権限・DAVE・声の行き来が Discord で通るかを、companion をつなぐ前に確かめるため。
use crate::RX_TICK_SAMPLES;

/// 黙ったとみなす長さ（20 ms の刻みの数）
const QUIET_TICKS: usize = 40;
/// これより短い声は返さない（咳・物音）
const MIN_VOICE_TICKS: usize = 10;
/// 1 回に返す上限（15 秒）。超えたらそこで返す
const MAX_TICKS: usize = 750;

#[derive(Default)]
pub struct Echo {
    buf: Vec<i16>,
    voice_ticks: usize,
    quiet: usize,
}

impl Echo {
    /// 20 ms の刻みを 1 つ渡す（`None` はオーナーが黙っている刻み）。返すべき声が揃ったら返す。
    pub fn tick(&mut self, voice: Option<&[i16]>) -> Option<Vec<i16>> {
        match voice {
            Some(s) => {
                self.buf.extend_from_slice(s);
                self.voice_ticks += 1;
                self.quiet = 0;
            }
            None if self.voice_ticks > 0 => {
                self.buf.extend(std::iter::repeat_n(0, RX_TICK_SAMPLES));
                self.quiet += 1;
            }
            None => return None,
        }
        let full = self.buf.len() >= MAX_TICKS * RX_TICK_SAMPLES;
        if self.quiet >= QUIET_TICKS || full {
            let enough = self.voice_ticks >= MIN_VOICE_TICKS;
            let out = std::mem::take(&mut self.buf);
            self.voice_ticks = 0;
            self.quiet = 0;
            return enough.then_some(out);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_the_voice_after_a_pause_and_drops_short_noises() {
        let mut e = Echo::default();
        let v = vec![7i16; RX_TICK_SAMPLES];
        assert!(e.tick(None).is_none());
        for _ in 0..20 {
            assert!(e.tick(Some(&v)).is_none());
        }
        let mut got = None;
        for _ in 0..QUIET_TICKS {
            got = got.or(e.tick(None));
        }
        let got = got.unwrap();
        assert_eq!(got.len(), (20 + QUIET_TICKS) * RX_TICK_SAMPLES);
        for _ in 0..3 {
            e.tick(Some(&v));
        }
        for _ in 0..QUIET_TICKS {
            assert!(e.tick(None).is_none(), "短い音は返さない");
        }
    }

    #[test]
    fn long_talk_is_cut_at_the_limit() {
        let mut e = Echo::default();
        let v = vec![1i16; RX_TICK_SAMPLES];
        let mut n = 0;
        while e.tick(Some(&v)).is_none() {
            n += 1;
        }
        assert_eq!(n + 1, MAX_TICKS);
    }
}
