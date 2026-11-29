#!/bin/zsh
# llama-server を、オーナーがいま動かしているのと同じ引数で立ち上げる（ログインで launchd から動かす用。手で動かしてもよい）。
# launchd のテンプレートは同じ場所の local.llama-server.plist。入れ方・外し方は docs/llama-autostart-r140.md（このスクリプトは launchctl を呼ばない）。
#
# 環境変数（バイナリとモデルはオーナーの手元のパスなので、リポジトリには書かない。付けなければ何もせず終わる）:
#   DC_LLAMA_BIN    llama-server の実ファイル。例: $HOME/cpm/llama/llama-b11818/llama-server
#   DC_LLAMA_MODEL  モデル（gguf）。例: $HOME/models/gemma-4-26b-a4b-it-qat-q4_0.gguf
#   DC_LLAMA_PORT   既定 8081（companion の既定の宛先 127.0.0.1:8081 と揃える。変えたら companion に --llm-http）
#   DC_LLAMA_EXTRA_ARGS  後ろに足す引数（例: "--threads 8"）。llama.cpp は同じ引数が 2 度あると後ろが効くので、既定を上書きもできる。
#                   --host はここでは受け付けない（下を参照）
#   DC_TRIAL        ログの置き場の親。既定 $HOME/desk-companion。ログは $DC_TRIAL/logs/llama-server-MMDD.log（立ち上げた日の名前）
#   DC_LLAMA_LOG_DIR  ログの置き場を直接決める（付ければ DC_TRIAL より優先）
#
# 二重に立てない: 同じポートで何かが HTTP で答えたら（読み込み中の 503 も含む）、何もせず 0 で終わる。
#   launchd の KeepAlive は SuccessfulExit=false なので、0 で終わったら立て直さない（いま手で動かしているものとぶつからない）。
# 外へ口を開けない: --host は 127.0.0.1 固定。0.0.0.0 にしない（LAN からモデルを使われる。llama-server に鍵は付けていない）。
set -u
umask 077

PORT=${DC_LLAMA_PORT:-8081}
LOGDIR=${DC_LLAMA_LOG_DIR:-${DC_TRIAL:-$HOME/desk-companion}/logs}
mkdir -p "$LOGDIR"
LOG=$LOGDIR/llama-server-$(date +%m%d).log
say_log() { print -r -- "$(date '+%m-%d %H:%M:%S') llama-server.sh: $*" >> "$LOG"; }

if [[ -z "${DC_LLAMA_BIN:-}" || -z "${DC_LLAMA_MODEL:-}" ]]; then
  say_log "DC_LLAMA_BIN と DC_LLAMA_MODEL を付けてください（立てない）"
  print -r -- "DC_LLAMA_BIN と DC_LLAMA_MODEL を付けてください" >&2
  exit 64
fi
if [[ ! -x "$DC_LLAMA_BIN" ]]; then
  say_log "動かせない: DC_LLAMA_BIN=$DC_LLAMA_BIN"
  exit 66
fi
if [[ ! -r "$DC_LLAMA_MODEL" ]]; then
  say_log "読めない: DC_LLAMA_MODEL=$DC_LLAMA_MODEL"
  exit 66
fi
if [[ ! "$PORT" =~ '^[0-9]+$' ]]; then
  say_log "ポートが数でない: DC_LLAMA_PORT=$PORT"
  exit 64
fi

# 足す引数はシェルの言葉の区切りで分ける（"..." の中の空白は 1 つの引数のまま）
EXTRA=(${(Q)${(z)${DC_LLAMA_EXTRA_ARGS:-}}})
for a in "${EXTRA[@]}"; do
  if [[ "$a" == --host || "$a" == --host=* ]]; then
    say_log "DC_LLAMA_EXTRA_ARGS の --host は受け付けない（127.0.0.1 固定）。立てない"
    exit 64
  fi
done

# 同じポートで既に答えているなら何もしない（curl の 000 は「つながらない」）
code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 3 "http://127.0.0.1:$PORT/health" 2>/dev/null)
if [[ -n "$code" && "$code" != 000 ]]; then
  say_log "127.0.0.1:$PORT はもう答えている（HTTP $code）ので立てない"
  exit 0
fi

say_log "立ち上げ: ${DC_LLAMA_BIN:t} ${DC_LLAMA_MODEL:t} ポート $PORT（足す引数 ${#EXTRA[@]} 個）"
exec >> "$LOG" 2>&1
# exec で置き換えるので、launchd の TERM はそのまま llama-server に届く
exec "$DC_LLAMA_BIN" \
  -m "$DC_LLAMA_MODEL" \
  --alias gemma-4-26b-a4b-it-qat-q4_0 \
  --host 127.0.0.1 --port "$PORT" \
  -c 32768 -np 2 --kv-unified -ngl 99 --jinja --reasoning off \
  --temp 0.7 --top-p 0.95 --top-k 100 --min-p 0 --repeat-penalty 1.03 \
  "${EXTRA[@]}"
