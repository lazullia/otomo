#!/bin/zsh
# 常駐（本物のマイク）。窓を閉じるか Esc で終わる。マイクが無ければ窓を出して待ち、つながったら聞き始める。
# マイクの許可が要るので、Mac の画面のターミナル.app から動かす（SSH の下では届く音がすべて 0 になる）。
# 先に companion mic-check --seconds 8 で、届いた量と強さを確かめられる（最大が 0 ならマイクの許可が無い）。
# r71: --start-db 6 はUSB スピーカーフォンで測った値（後ろに --start-db を書けば替えられる。docs/records/history.md §77）。
# 引数はそのまま companion live に渡す（例: --turns 3、--hang 500、--start-db 10、--self-ref、--no-ambient）。記録は logs/live-<時刻>.log
# DC_COMPANION_BIN で動かす companion を替えられる（既定は $T/app-target/release/companion。常駐のビルドに触らずに新しい版を試すとき）
# r106: 記録・声の一時ファイルなど、ここから作るものは自分だけが読める形に（companion も記録は 0600 で作る）
umask 077
APP=$(cd "$(dirname "$0")/.." && pwd)
T=${DC_TRIAL:-$HOME/desk-companion}
M=$T/model2-runtime/DeepSeek
BIN=${DC_COMPANION_BIN:-$T/app-target/release/companion}
mkdir -p $T/logs
exec $BIN live --haas $T/haas/metal/libspeech.dylib $T/haas/Haas-616M-ja-v1.0-Q8_0.gguf \
  --window $M/大肥鱼.model3.json --core $T/cubism-core/CubismSdkForNative-5-r.5/Core/dll/macos/libLive2DCubismCore.dylib --idle $M/Animation/IDLE.motion3.json \
  --irodori $APP/scripts/irodori-voice-mac.sh --start-db 6 --log $T/logs/live-$(date +%m%d-%H%M).log "$@"
