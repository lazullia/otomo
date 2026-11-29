//! r105・r115: 待っている間に、返事の作り手（LLM）と声の作り手を決めた間隔で温める（鳴らさない）

use super::*;

/// 温める時刻と回数。待っていない間（話しかけ・返事・声の間）とおやすみモードの間は数え直す
pub(super) struct KeepWarm {
    llm_every_ms: u64,
    llm_at: u64,
    llm_n: usize,
    voice_at: u64,
    voice_n: u64,
}

impl KeepWarm {
    /// `llm_every_s` が 0 なら LLM は温めない
    pub(super) fn new(now: u64, llm_every_s: u64) -> Self {
        Self {
            llm_every_ms: llm_every_s * 1000,
            llm_at: now + llm_every_s * 1000,
            llm_n: 0,
            voice_at: now + VOICE_KEEP_WARM_S * 1000,
            voice_n: 0,
        }
    }

    /// 1 回分。`idle` は待っていて、おやすみモードでないとき。`warm_llm(n)`・`warm_voice()` は頼めたら true。
    /// 記録に書く行を返す（LLM は最初とおよそ 1 時間ごと、声はおよそ 2 時間ごと）
    pub(super) fn tick(
        &mut self,
        now: u64,
        idle: bool,
        mut warm_llm: impl FnMut(usize) -> bool,
        mut warm_voice: impl FnMut() -> bool,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        if self.llm_every_ms > 0 {
            if !idle {
                self.llm_at = now + self.llm_every_ms;
            } else if now >= self.llm_at {
                self.llm_at = now + self.llm_every_ms;
                if warm_llm(self.llm_n) {
                    self.llm_n += 1;
                    let every_s = self.llm_every_ms / 1000;
                    if self.llm_n == 1 || self.llm_n as u64 % (3600 / every_s).max(1) == 0 {
                        lines.push(format!(
                            "LLM の重みを温めた（r105、{every_s} 秒ごと、{} 回目。鳴らさない）",
                            self.llm_n
                        ));
                    }
                }
            }
        }
        if !idle {
            self.voice_at = now + VOICE_KEEP_WARM_S * 1000;
        } else if now >= self.voice_at {
            self.voice_at = now + VOICE_KEEP_WARM_S * 1000;
            // r130: 頼めたときだけ数えて書く（作り手が手いっぱいなら次の回に）
            if warm_voice() {
                self.voice_n += 1;
            } else {
                return lines;
            }
            if self.voice_n == 1 || self.voice_n % (7200 / VOICE_KEEP_WARM_S).max(1) == 0 {
                lines.push(format!(
                    "声の作り手を温めた（r115、{VOICE_KEEP_WARM_S} 秒ごと、{} 回目。鳴らさない）",
                    self.voice_n
                ));
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warms_only_while_idle_and_restarts_the_count_when_busy() {
        let mut k = KeepWarm::new(0, 240);
        let (mut llm, mut voice) = (Vec::new(), 0);
        let mut step = |k: &mut KeepWarm, now: u64, idle: bool| {
            k.tick(
                now,
                idle,
                |n| {
                    llm.push(n);
                    true
                },
                || {
                    voice += 1;
                    true
                },
            )
        };
        assert!(step(&mut k, 239_999, true).is_empty());
        let l = step(&mut k, 240_000, true);
        assert_eq!(l.len(), 1, "最初は書く: {l:?}");
        // 話していた間は数え直す
        step(&mut k, 300_000, false);
        assert!(step(&mut k, 539_999, true).is_empty());
        step(&mut k, 540_000, true);
        // 声は 900 秒（話していた 300 秒から数え直して 1,200 秒）
        assert!(step(&mut k, 1_199_999, true)
            .iter()
            .all(|x| !x.contains("声")));
        let l = step(&mut k, 1_200_000, true);
        assert!(l.iter().any(|x| x.contains("声の作り手を温めた")), "{l:?}");
        assert_eq!(llm, vec![0, 1, 2]);
        assert_eq!(voice, 1);
    }

    /// r130: 声の作り手が手いっぱいで頼めなかった回は数えず、書かない
    #[test]
    fn r130_voice_warm_not_counted_when_it_could_not_ask() {
        let mut k = KeepWarm::new(0, 0);
        let mut ok = false;
        let at = VOICE_KEEP_WARM_S * 1000;
        assert!(k.tick(at, true, |_| true, || ok).is_empty());
        ok = true;
        let l = k.tick(2 * at, true, |_| true, || ok);
        assert!(l.iter().any(|x| x.contains("1 回目")), "{l:?}");
    }

    #[test]
    fn llm_off_when_every_is_zero() {
        let mut k = KeepWarm::new(0, 0);
        let mut asked = 0;
        k.tick(
            10_000_000,
            true,
            |_| {
                asked += 1;
                true
            },
            || true,
        );
        assert_eq!(asked, 0);
    }
}
