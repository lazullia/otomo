#!/bin/zsh
# 常駐を、マイクの代わりに WAV（asr/samples の CC0 の 3 本。試しの場所の asr-samples/ に置いたもの）を流して確かめる。
# Haas → llama-server（HTTP）→ Irodori（サンプル参照）→ 口 → 窓。流し終えたら終わる。記録は logs/live-sim-<時刻>.log
# 引数はそのまま companion live に渡す。
# r19: CC0 の 3 本には呼びかけが無いので、既定では --wake-off（いつも答える）で流す。呼びかけの照合も通すときは
# DC_SIM_WAKE=1 を付ける（そのときは 3 本とも「呼びかけでない」として捨てられる）。
APP=$(cd "$(dirname "$0")/.." && pwd)
T=${DC_TRIAL:-$HOME/desk-companion}
S=$T/asr-samples
WAKE=--wake-off
[ "$DC_SIM_WAKE" = 1 ] && WAKE=
exec $APP/scripts/live.sh $WAKE --mic-wav $S/ckali-花火.wav $S/ckali-蕎麦.wav $S/ckali-来日.wav --log $T/logs/live-sim-$(date +%m%d-%H%M).log "$@"
