#!/bin/sh
# r51: 設定の検査だけ。Mac の設定は変えない。
# sudo / launchctl / tccutil / caffeinate は呼ばない。
# 秘密の中身は読まない。各ブリッジの --check-config にファイルパスを渡すだけ。
# 実接続で常駐するのは、docs/live-runbook-r51.md の「【ここでオーナー作業】」。
set -eu
ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
fail=0
run() {
  name=$1
  bin=$2
  cfg=$3
  if [ -z "$cfg" ]; then
    echo "skip $name （設定パスが空）"
    return 0
  fi
  if [ ! -x "$bin" ]; then
    echo "skip $name （バイナリが無い: $bin）"
    return 0
  fi
  echo "== $name --check-config =="
  if "$bin" --check-config "$cfg"; then
    echo "ok $name"
  else
    echo "ng $name （終了 $?）"
    fail=1
  fi
}
# 環境変数はパスだけ。値の例はダミー。
# MAIL_BRIDGE, CAL_BRIDGE, HA_BRIDGE … 実行ファイル
# MAIL_CONFIG, CAL_CONFIG, HA_CONFIG … リポジトリの外の設定
run mail "${MAIL_BRIDGE:-}" "${MAIL_CONFIG:-}"
run cal "${CAL_BRIDGE:-}" "${CAL_CONFIG:-}"
run ha "${HA_BRIDGE:-}" "${HA_CONFIG:-}"
echo "検査だけ終了。常駐は docs/live-runbook-r51.md 。リポジトリ: $ROOT"
exit "$fail"
