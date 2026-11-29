#!/bin/zsh
# r70: .app（scripts/mac-app.sh で作る）として companion を立ち上げ、終わるまで待つ。SSH の下からでもマイクの音が届く
# （許可はアプリが持つ。初回だけ Mac の画面に許可の画面が出る）。
#   scripts/app-run.sh mic-check --seconds 8
#   scripts/app-run.sh echo-check --irodori      （--irodori だけなら scripts/irodori-voice-mac.sh を足す）
#   scripts/app-run.sh live [引数]               （live.sh と同じ既定の引数を足す。記録は logs/live-<時刻>.log）
#   scripts/app-run.sh stop                      （動いているアプリを止める）
# 画面に出る分は logs/app-<cmd>-<時刻>.out に書き、終わったら最後の 40 行を出す（会話の文は --log-text のときだけ記録に入る）。
# r106: 作るもの（logs/・画面の分）は自分だけが読める形に。ただし open で立ち上げたアプリには umask が届かない
# （launchd の下で動く）ので、記録の 0600 は companion 側（Logger・open_private）で決めている
umask 077
APP_SRC=$(cd "$(dirname "$0")/.." && pwd)
T=${DC_TRIAL:-$HOME/desk-companion}
APP=$T/mic-app/DeskCompanion.app
EXE=$APP/Contents/MacOS/companion
[ -x $EXE ] || { echo "先に scripts/mac-app.sh でアプリを作ってください"; exit 2; }
cmd=$1; shift
# r110: pgrep・pkill は LC_ALL=C で（open -W の壊れた引数で UTF-8 の pgrep -f が「illegal byte sequence」になり、止められなかった）
if [ "$cmd" = stop ]; then
  LC_ALL=C pkill -INT -f "^$EXE" && echo "止めた" || echo "動いていない"
  exit 0
fi
[ -n "$cmd" ] || { sed -n '2,8p' "$0"; exit 2; }
if LC_ALL=C pgrep -f "^$EXE" > /dev/null; then
  echo "アプリがもう動いている（scripts/app-run.sh stop で止められる）"; exit 1
fi
mkdir -p $T/logs
stamp=$(date +%m%d-%H%M%S)
OUT=$T/logs/app-$cmd-$stamp.out
in=("$@")
args=()
# --irodori の後に道筋が無ければ、いつもの仲立ちを足す
for ((i = 1; i <= ${#in}; i++)); do
  args+=("${in[i]}")
  if [ "${in[i]}" = --irodori ] && { [ $i -eq ${#in} ] || [[ "${in[i+1]}" == --* ]]; }; then
    args+=("$APP_SRC/scripts/irodori-voice-mac.sh")
  fi
done
if [ "$cmd" = live ]; then
  # live.sh と同じ既定（変えたら両方そろえる）
  M=$T/model2-runtime/DeepSeek
  args=(--haas $T/haas/metal/libspeech.dylib $T/haas/Haas-616M-ja-v1.0-Q8_0.gguf
    --window $M/大肥鱼.model3.json --core $T/cubism-core/CubismSdkForNative-5-r.5/Core/dll/macos/libLive2DCubismCore.dylib --idle $M/Animation/IDLE.motion3.json
    --irodori $APP_SRC/scripts/irodori-voice-mac.sh --start-db 6 --log $T/logs/live-$stamp.log "${args[@]}")
fi
: > $OUT && chmod 600 $OUT
echo "立ち上げ: $cmd（画面の分は $OUT）"
open -W -n $APP --stdout $OUT --stderr $OUT --env DC_TRIAL=$T --args $cmd "${args[@]}"
code=$?
tail -40 $OUT
exit $code
