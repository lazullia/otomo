#!/bin/zsh
# r140: llama-server の用意ができる（/health が 200 を返す）まで待つ。上限を過ぎたら 1 で終わる。生成の頼みは送らない。
# 使い方: wait-llm.sh [上限の秒] [URL]
#   上限の秒  既定 $DC_WAIT_LLM_SECS か 300（35B のモデルの読み込みは、ログイン直後のディスクだと数分かかりうる）
#   URL       既定 $DC_WAIT_LLM_URL か http://127.0.0.1:${DC_LLAMA_PORT:-8081}/health
# llama-server の /health は、読み込み中は 503、できたら 200。curl -f で 200 番台だけを「できた」とみなす。
# 終わりの値: 0 = できた、1 = 時間切れ、64 = 引数の打ち間違い。出力は 1 行ずつ（run-all.sh はログへ足す）
set -u
SECS=${1:-${DC_WAIT_LLM_SECS:-300}}
URL=${2:-${DC_WAIT_LLM_URL:-http://127.0.0.1:${DC_LLAMA_PORT:-8081}/health}}
if [[ ! "$SECS" =~ '^[0-9]+$' ]]; then
  print -r -- "wait-llm.sh: 上限の秒が数でない（$SECS）" >&2
  exit 64
fi
t0=$(date +%s)
while true; do
  if curl -fsS -o /dev/null --max-time 2 "$URL" 2>/dev/null; then
    print -r -- "$(date '+%m-%d %H:%M:%S') wait-llm.sh: LLM の用意ができた（$(( $(date +%s) - t0 )) 秒待った）"
    exit 0
  fi
  if (( $(date +%s) - t0 >= SECS )); then
    print -r -- "$(date '+%m-%d %H:%M:%S') wait-llm.sh: $SECS 秒待っても LLM の用意ができない（$URL）"
    exit 1
  fi
  sleep 2
done
