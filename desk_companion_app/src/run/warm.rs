//! r105・r115: 待っている間に、返事の作り手（LLM）と声の作り手を決めた間隔で温める（鳴らさない）

use super::*;

/// 話し始めの温め（r18）の最短間隔（ms）。直近で声の作り手が動いていれば MPS は温まったままなので、
/// 生活音・テレビ音声などの連続トリガで GPU を無駄に起こさない
pub(super) const START_WARM_COOLDOWN_MS: u64 = 120_000;
/// 呼びかけ待ち中（窓が閉じている間）に話し始めの温めを送る最低の床からの強さ（dB）。
/// 小さな生活音の揺らぎでは GPU を起こさず、明確な呼びかけや窓が開いている間だけ温める
pub(super) const START_WARM_PASSIVE_DELTA_DB: f32 = 10.0;

/// 直近に声の作り手が動いた時刻（温めまたは話し終えの新しい方）。まだ動いていなければ None
pub(super) fn latest_voice_activity(last_warm: Option<u64>, last_talk_end: u64) -> Option<u64> {
    match (last_warm, last_talk_end) {
        (Some(w), t) if t > 0 => Some(w.max(t)),
        (Some(w), _) => Some(w),
        (None, t) if t > 0 => Some(t),
        (None, _) => None,
    }
}

/// 話し始め（`EndpointEvent::Started`）で声の作り手を温めるか。
/// - 直近 `START_WARM_COOLDOWN_MS` 以内に温め・発話があれば送らない（すでに温まっている）
/// - 呼びかけ待ち中（`!engaged_voice`）は `delta_db >= START_WARM_PASSIVE_DELTA_DB` のときだけ送る
pub(super) fn should_warm_on_start(
    now: u64,
    last_voice_at: Option<u64>,
    engaged_voice: bool,
    delta_db: f32,
) -> bool {
    if last_voice_at.is_some_and(|t| now.saturating_sub(t) < START_WARM_COOLDOWN_MS) {
        return false;
    }
    engaged_voice || delta_db >= START_WARM_PASSIVE_DELTA_DB
}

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

    #[test]
    fn start_warm_respects_cooldown_and_passive_delta_threshold() {
        // 初回: 呼びかけ待ち中は床+10 dB 以上だけ温める
        assert!(!should_warm_on_start(10_000, None, false, 7.5));
        assert!(should_warm_on_start(10_000, None, false, 10.0));
        // 窓が開いている（会話中）なら静かな声でも温める
        assert!(should_warm_on_start(10_000, None, true, 6.5));
        // 直近 START_WARM_COOLDOWN_MS 以内なら大きな声でも温め直さない
        assert!(!should_warm_on_start(
            10_000 + START_WARM_COOLDOWN_MS - 1,
            Some(10_000),
            true,
            30.0
        ));
        assert!(!should_warm_on_start(
            10_000 + START_WARM_COOLDOWN_MS - 1,
            Some(10_000),
            false,
            30.0
        ));
        // クールダウン明けは再度温め可能
        assert!(should_warm_on_start(
            10_000 + START_WARM_COOLDOWN_MS,
            Some(10_000),
            false,
            12.0
        ));
        assert!(!should_warm_on_start(
            10_000 + START_WARM_COOLDOWN_MS,
            Some(10_000),
            false,
            8.0
        ));
        // latest_voice_activity は温めと話し終えの新しい方を返す
        assert_eq!(latest_voice_activity(None, 0), None);
        assert_eq!(latest_voice_activity(Some(5_000), 0), Some(5_000));
        assert_eq!(latest_voice_activity(None, 9_000), Some(9_000));
        assert_eq!(latest_voice_activity(Some(12_000), 9_000), Some(12_000));
        assert_eq!(latest_voice_activity(Some(5_000), 9_000), Some(9_000));
    }
}
