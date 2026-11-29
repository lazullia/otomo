#!/bin/sh
# Mac で Irodori-TTS の仲立ち（voice_irodori/irodori_voice_server.py）を立てる。companion の --irodori にこのファイルを渡す。
# Irodori の環境（Python 3.11 の venv・モデル）は試しの場所の irodori/。既定は MPS（Metal）。IRODORI_DEVICE=cpu で CPU。
# 声は標準出力のパイプでだけ返す（ファイルに書かない）。IRODORI_SEED（整数・none）をそのまま渡せる。
# 既定はサンプルの声を参照にする。置き場の既定は試しの場所の r15-refs/（オーナーが用意した声。IRODORI_REF_DIR か companion の
# --ref-dir・--ref で変えられる）。読めない・5 秒未満なら自己参照に戻る。companion の --self-ref・--no-ref で切り替え。
# IRODORI_SPK_CHECK=1 なら返事のたびに参照との話者の近さ（ECAPA）を記録に出す（r15-spkdeps/ と irodori/hf/spk-ecapa を使う）。
T=${DC_TRIAL:-$HOME/desk-companion}
I=$T/irodori
export PYTHONPATH=$I/src HF_HOME=$I/hf HF_HUB_DISABLE_TELEMETRY=1 HF_HUB_OFFLINE=1
export IRODORI_DEVICE=${IRODORI_DEVICE:-mps}
export PYTORCH_ENABLE_MPS_FALLBACK=1
export IRODORI_REF_DIR=${IRODORI_REF_DIR:-$T/r15-refs}
if [ "$IRODORI_SPK_CHECK" = "1" ]; then
  export PYTHONPATH=$PYTHONPATH:$T/r15-spkdeps IRODORI_SPK_DIR=$I/hf/spk-ecapa
fi
exec $I/src/.venv/bin/python "$(cd "$(dirname "$0")/.." && pwd)/voice_irodori/irodori_voice_server.py"
