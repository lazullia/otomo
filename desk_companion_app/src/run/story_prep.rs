//! r101: おやすみモードの声を空いた時間に前もって作る

use super::*;

/// r101: 会話が無くなってからこれだけたったら、台本の声を前もって作り始める
pub const PREPARE_IDLE_MS: u64 = 30 * 60_000;
/// r101: 作り終えた後・台本が無いとき、置き場を見直す間
pub const PREPARE_RECHECK_MS: u64 = 30 * 60_000;

/// r101: 空いた時間に前もって作る台本の声の進み
#[derive(Debug, Default)]
pub(super) struct Prep {
    /// 台本のファイルの名前（空なら台本が無い）
    pub(super) name: String,
    /// 夜に声へ渡すのと同じ切れ端（絵文字つき）
    pub(super) pieces: Vec<String>,
    pub(super) idx: usize,
    pub(super) round: u32,
    pub(super) k: u32,
    pub(super) started: u64,
    pub(super) done: bool,
    pub(super) checked: u64,
}

/// r101: 1 つ進める。作り手が空いていれば、次の切れ端を `round` 番目の seed で 1 つ頼む（返事は作り手の側で捨てる。
/// 仲立ちが聞き取りで選んでメモリの中に取っておき、夜の同じ文の頼みにそれを返す）
pub(super) fn prepare_step(
    prep: &mut Option<Prep>,
    story: Option<&crate::story::Story>,
    voice: &mut dyn VoiceSource,
    look: &StoryLook,
    now: u64,
    log: &mut Logger,
) {
    let Some(st) = story else { return };
    let k = st.cfg.prepare;
    // 夜の窓（お話の時間）には作らない（寝ている横で GPU を回さない・お話の声と取り合わない）
    let (_, min, _) = crate::story::local_now();
    if k < 2 || crate::story::in_window(min, st.cfg.window) || !voice.prepare_idle() {
        return;
    }
    let recheck = match prep {
        None => true,
        Some(p) => p.done && now >= p.checked + PREPARE_RECHECK_MS,
    };
    if recheck {
        let next = st.next_script();
        let name = next.as_ref().map(|n| n.0.clone()).unwrap_or_default();
        match (next, prep.as_mut()) {
            (_, Some(p)) if p.name == name => p.checked = now,
            (Some((name, segs)), _) => {
                let pieces: Vec<String> = segs
                    .iter()
                    .flat_map(|s| voice.prepare_pieces(&story_say(look, s)))
                    .collect();
                log.line(format!(
                    "おやすみモードの声を前もって作る（r101）: 台本「{name}」の {} 切れ端を {k} 通りずつ（空いた時間に 1 つずつ。声はメモリの中だけ）",
                    pieces.len()
                ));
                *prep = Some(Prep {
                    name,
                    pieces,
                    k,
                    started: now,
                    checked: now,
                    ..Prep::default()
                });
            }
            (None, _) => {
                *prep = Some(Prep {
                    done: true,
                    checked: now,
                    ..Prep::default()
                })
            }
        }
    }
    let Some(p) = prep.as_mut() else { return };
    if p.done || p.pieces.is_empty() {
        return;
    }
    let cap = look.as_ref().and_then(|l| l.1.as_deref());
    if voice.prepare(&p.pieces[p.idx], cap, p.round) {
        p.idx += 1;
        if p.idx == p.pieces.len() {
            p.idx = 0;
            p.round += 1;
            log.line(format!(
                "おやすみモードの声を前もって作る（r101）: 台本「{}」の {} 通り目まで頼んだ（始めてから {} 分）",
                p.name,
                p.round,
                now.saturating_sub(p.started) / 60_000
            ));
            if p.round >= p.k {
                p.done = true;
                p.checked = now;
            }
        }
    }
}

/// r97: おやすみモードで声に渡す文（話し方の絵文字を頭に付ける）
pub(super) fn story_say(look: &StoryLook, text: &str) -> String {
    match look {
        Some((p, _, _)) if !p.is_empty() => format!("{p}{text}"),
        _ => text.to_string(),
    }
}
