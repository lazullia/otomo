//! r54・r79: 話している間の割り込みの聞き分けと、長い話しかけの記録

use super::*;

/// r79: 相づちかを決める聞き取りの番号（下見の番号とぶつからない値）
pub(super) const BC_SEQ: u64 = u64::MAX;

/// r79: 割り込みと相づちの聞き分けの見張りの結果
pub(super) enum BcEv {
    None,
    /// 強い声の話し始め。音量を下げて様子を見る（声の強さ・床）
    Duck(f32, f32),
    /// 声が `decide_ms` を超えて続いた。止めて聞く（声の強さ・床）
    Stop(f32, f32),
    /// 決める前に声が終わった（発話・声の部分 ms）。聞き取って決める
    Short(desk_companion_proto::audio::AudioBuffer, u64),
    /// 発話にならずに終わった（短すぎて捨てた等）。音量を戻す
    Restore,
}

#[allow(clippy::too_many_arguments)]
/// r79: `barge_watch` の聞き分けつき。`ducked` は音量を下げている間、`pending` は短い声の聞き取りを待っている間
pub(super) fn barge_watch_bc(
    m: &mut LiveMic,
    bi: crate::barge::BargeIn,
    bc: crate::barge::Backchannel,
    sound_start: Option<u64>,
    now: u64,
    listening: &mut bool,
    ducked: bool,
    pending: bool,
) -> BcEv {
    if !*listening && bi.armed(sound_start, now) {
        m.set_muted(false);
        *listening = true;
    }
    if !*listening {
        return BcEv::None;
    }
    for e in m.poll() {
        match e {
            EndpointEvent::Utterance {
                mut audio,
                voiced_ms,
                ..
            } => {
                if ducked && !pending && voiced_ms <= bc.decide_ms {
                    return BcEv::Short(audio, voiced_ms);
                }
                // 下げていない（弱い声。回り込みかもしれない）・聞き取りを待っている間の発話は聞かない
                audio.wipe();
            }
            EndpointEvent::Pause { mut audio, .. } | EndpointEvent::Part { mut audio, .. } => {
                audio.wipe()
            }
            EndpointEvent::Dropped { .. } if ducked && !pending => return BcEv::Restore,
            _ => {}
        }
    }
    if !m.in_speech() {
        return if ducked && !pending {
            BcEv::Restore
        } else {
            BcEv::None
        };
    }
    let db = m.voiced_db_so_far();
    if ducked && !pending && m.voiced_ms_so_far() > bc.decide_ms {
        return BcEv::Stop(db, m.floor_db());
    }
    if !ducked && bi.fires(true, db) {
        return BcEv::Duck(db, m.floor_db());
    }
    BcEv::None
}

/// r54: 割り込みの見張り（話している間に毎回呼ぶ）。声の出始めから guard_ms たったらマイクを開け（`listening`）、
/// 強い声の話し始めが来たら (声の強さ dBFS, 床 dB) を返す。弱い声で区切れた発話は聞かずに捨てる。
pub(super) fn barge_watch(
    m: &mut LiveMic,
    bi: crate::barge::BargeIn,
    sound_start: Option<u64>,
    now: u64,
    listening: &mut bool,
) -> Option<(f32, f32)> {
    if !*listening && bi.armed(sound_start, now) {
        m.set_muted(false);
        *listening = true;
    }
    if !*listening {
        return None;
    }
    for e in m.poll() {
        // 自分の声の回り込みかもしれない
        match e {
            EndpointEvent::Utterance { mut audio, .. }
            | EndpointEvent::Pause { mut audio, .. }
            | EndpointEvent::Part { mut audio, .. } => audio.wipe(),
            _ => {}
        }
    }
    let db = m.voiced_db_so_far();
    bi.fires(m.in_speech(), db).then(|| (db, m.floor_db()))
}

/// r79・r99: 話している途中の短い声を聞き取った結果の見分け（相づち・切れ端・自分の声の回り込みなら話し続ける）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BcJudge {
    Backchannel,
    /// 言いかけの切れ端（`--hold-fragments` のときだけ）。続けて話したら頭につなぐ
    Fragment,
    /// 話している文と重なる（自分の声がマイクに回り込んだ）
    Echo,
    /// 相づちでない短い声（止めて聞く）
    Other,
}

impl BcJudge {
    /// 話し続けるか
    pub(super) fn keep(self) -> bool {
        self != BcJudge::Other
    }

    /// 記録に書く理由
    pub(super) fn why(self) -> &'static str {
        match self {
            BcJudge::Backchannel => "相づち",
            BcJudge::Fragment => "短い切れ端",
            BcJudge::Echo => "自分の声の回り込み（話している文と重なる）",
            BcJudge::Other => "相づちでない短い声",
        }
    }
}

/// 聞き取った短い声 `text` を、話している文 `reply` と比べて見分ける（上から順に決める）
pub(super) fn bc_judge(text: &str, reply: &str, hold_fragments: bool) -> BcJudge {
    if crate::barge::is_backchannel(text) {
        BcJudge::Backchannel
    } else if hold_fragments && crate::fragment::is_fragment(text) {
        BcJudge::Fragment
    } else if crate::barge::echo_overlap(text, reply) >= crate::barge::ECHO_OVERLAP {
        BcJudge::Echo
    } else {
        BcJudge::Other
    }
}

/// 割り込みで止めたあと、呼びかけなしで聞く窓を開ける。呼びかけへの返事の途中ならその窓、
/// r76: ほかの声（知らせ・ラジオ・外のイベントも）の途中なら割り込みの窓
pub(super) fn open_after_barge(live: Option<&mut LiveCfg>, now: u64, log: &mut Logger) {
    let Some(l) = live else { return };
    if let Some(ms) = l.wake.on_listen(now) {
        log.line(format!(
            "聞き取りの窓を開けた（{} 秒。呼びかけなしで聞く）",
            ms as f64 / 1000.0
        ));
    } else if l.wake.open_for_barge(now) {
        log.line(format!(
            "聞き取りの窓を開けた（{} 秒。割り込みなので呼びかけなしで聞く）",
            l.wake.cfg.window_ms as f64 / 1000.0
        ));
    }
}

/// r118: 話し終えの記録に足す、長い話しかけ・上限で切ったことの説明（どちらでもなければ空。今までの記録は変えない）
pub fn long_note(joined: Option<crate::listen::Joined>, cut: bool, last_ms: u64) -> String {
    let cut = if cut {
        "。長さの上限で切った（続きは聞かない）"
    } else {
        ""
    };
    match joined {
        Some(j) => format!(
            "（長い話しかけ: 前の区切り {} 本につなぐ。全体 {} ms）{cut}",
            j.parts,
            j.prior_ms + last_ms
        ),
        None => cut.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bc_judge_keeps_the_old_order_and_reasons() {
        let reply = "明日は朝から晴れて、気温も上がりそうだよ";
        assert_eq!(bc_judge("なるほど！", reply, true), BcJudge::Backchannel);
        assert_eq!(bc_judge("この", reply, true), BcJudge::Fragment);
        assert_eq!(
            bc_judge("この", reply, false),
            BcJudge::Other,
            "切れ端は --hold-fragments のときだけ"
        );
        assert_eq!(
            bc_judge("朝から晴れて気温も上がりそう", reply, false),
            BcJudge::Echo
        );
        assert_eq!(
            bc_judge("電気を消してくれる？", reply, true),
            BcJudge::Other
        );
        assert!(BcJudge::Echo.keep() && !BcJudge::Other.keep());
        assert_eq!(BcJudge::Fragment.why(), "短い切れ端");
        assert_eq!(BcJudge::Other.why(), "相づちでない短い声");
    }
}
