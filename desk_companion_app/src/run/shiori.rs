use super::*;

pub(super) fn shiori_tick(
    live: Option<&mut LiveCfg>,
    memory: Option<&crate::memory::Memory>,
    voice: &mut dyn VoiceSource,
    busy: bool,
    log: &mut Logger,
) {
    let Some(l) = live else { return };
    let quiet = l.ext.as_ref().and_then(|x| x.gate.policy.quiet);
    let t = l
        .ext
        .as_ref()
        .map(|x| x.clock.now())
        .unwrap_or_else(|| crate::notice::Clock::system().now());
    let Some(n) = l.shiori_night.as_mut() else {
        return;
    };
    n.tick(t, quiet.as_ref(), memory, voice, busy, log);
}
