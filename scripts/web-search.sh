#!/bin/zsh
# r81: 調べもの（--delegate-search）の既定のコマンド。引数 1 つ（調べる言葉）を受け、見つかったことを数行で標準出力に書く。
# 見つからなければ何も書かずに終わる（終了 0）。companion は 20 秒で止める。
#
# 使う先: 日本語版ウィキペディアの公開の API（https://ja.wikipedia.org/w/api.php。キー・登録なし）。
# 送るのは調べる言葉だけ。User-Agent は一般の名前（連絡先は入れない）。
# ほかの検索（有料・キーの要るもの）に替えるときは、同じ形（引数 1 つ → 標準出力に文）のスクリプトを作って
# --delegate-search にその道筋を渡す。キーはスクリプトの外（環境変数など）に置き、リポジトリに入れない。
set -u
q="${1:-}"
[ -z "$q" ] && exit 0
UA="desk-companion/0.1 (local prototype)"
API="https://ja.wikipedia.org/w/api.php"
json=$(curl -sS -m 12 -A "$UA" -G "$API" \
  --data-urlencode "action=query" \
  --data-urlencode "format=json" \
  --data-urlencode "generator=search" \
  --data-urlencode "gsrsearch=$q" \
  --data-urlencode "gsrlimit=2" \
  --data-urlencode "prop=extracts" \
  --data-urlencode "exintro=1" \
  --data-urlencode "explaintext=1" \
  --data-urlencode "exsentences=3" 2>/dev/null) || exit 0
print -r -- "$json" | /usr/bin/python3 -I -c '
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(0)
pages = sorted((d.get("query") or {}).get("pages", {}).values(), key=lambda p: p.get("index", 99))
shown = 0
for p in pages:
    t = (p.get("extract") or "").strip().replace("\n", " ")
    if t:
        print(str(p.get("title", "")) + ": " + t)
        shown += 1
if shown:
    print("出典: ウィキペディア")
'
