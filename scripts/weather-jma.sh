#!/bin/zsh
# r85: 天気予報（--weather）の既定のコマンド。引数 1 つ（場所。例「東京都千代田区」）を受け、気象庁の予報を 1 行で標準出力に書く。
# 取れなければ何も書かずに終わる（終了 0）。companion は 30 分おきに裏で動かし、天気の言葉が聞こえたときだけ返事の頼みに添える。
#
# 使う先: 気象庁の防災情報の JSON（https://www.jma.go.jp/bosai/ 。キー・登録なし）
#   地域の表 common/const/area.json（${DC_TRIAL}/cache/ に 1 日置いて使い回す）と、予報 forecast/data/forecast/<府県>.json
# 送るのは府県の番号だけ（場所の言葉は手元で表と照らす）。User-Agent は一般の名前（連絡先は入れない）。
# 出典: 気象庁ホームページ（予報の文は手を加えず、空白を詰めただけ）
# r87: 警報・注意報（warning/data/r8/<府県>.json、2026 年からの形）を、場所の市区町村（政令市なら区ごと）について 1 行足す。
#   取るのは予報と同じ 1 日 3 回（${DC_TRIAL}/cache/ に「日付と時間帯」つきで置き、5 時 10 分・11 時 10 分・17 時 10 分を
#   またいだら取り直す。同じ時間帯に起動し直したときは置いたものを使う。オーナーの話「3回ぐらい取り直してもいいかも」）。
#   いつ確かめたかを行に書く（その後に出たものは次の日まで分からない）
set -u
place="${1:-}"
[ -z "$place" ] && exit 0
UA="desk-companion/0.1 (local prototype)"
BASE="https://www.jma.go.jp/bosai"
cache="${DC_TRIAL:-}/cache"
area=""
if [ -n "${DC_TRIAL:-}" ]; then
  mkdir -p "$cache" 2>/dev/null
  f="$cache/jma-area.json"
  if [ ! -s "$f" ] || [ -n "$(find "$f" -mmin +1440 2>/dev/null)" ]; then
    curl -sS -m 12 -A "$UA" "$BASE/common/const/area.json" -o "$f.tmp" 2>/dev/null && mv "$f.tmp" "$f"
  fi
  [ -s "$f" ] && area=$(cat "$f")
fi
[ -z "$area" ] && area=$(curl -sS -m 12 -A "$UA" "$BASE/common/const/area.json" 2>/dev/null)
[ -z "$area" ] && exit 0
# 場所の言葉 → 府県（office）・一次細分区域（class10）・気温の地点の名前の候補・市区町村（class20、警報・注意報）
read -r office c10 point c20s <<<"$(print -r -- "$area" | /usr/bin/python3 -I -c '
import json, sys
place = sys.argv[1].replace(" ", "")
d = json.load(sys.stdin)
offices, c10s, c15s, c20s = d["offices"], d["class10s"], d["class15s"], d["class20s"]
def up10(c20):
    p = c20s[c20]["parent"]
    return c15s[p]["parent"] if p in c15s else p
office = next((k for k, v in offices.items() if place.startswith(v["name"])), None)
rest = place[len(offices[office]["name"]):] if office else place
if not office:
    # 北海道などは府県の名前が地方ごと（例「石狩・空知・後志地方」）。都道府県の名前を外した残りで市区町村を引く
    for i, ch in enumerate(place):
        if ch in "都道府県" and i < 5:
            rest = place[i + 1:]
            break
cands = [k for k, v in c20s.items() if rest and (v["name"].startswith(rest) or rest.startswith(v["name"]))]
if office:
    cands = [k for k in cands if c10s.get(up10(k), {}).get("parent") == office]
c10 = up10(cands[0]) if cands else None
if not office and c10:
    office = c10s[c10]["parent"]
point = (c20s[cands[0]]["name"] if cands else rest)
for s in ("市", "区", "町", "村"):
    point = point.split(s)[0] if s in point else point
codes = ",".join(cands) or "-"
print(office or "-", c10 or "-", point or "-", codes)
' "$place")"
[ "$office" = "-" ] && exit 0
json=$(curl -sS -m 12 -A "$UA" "$BASE/forecast/data/forecast/$office.json" 2>/dev/null) || exit 0
print -r -- "$json" | /usr/bin/python3 -I -c '
import json, sys
c10, point = sys.argv[1], sys.argv[2]
try:
    d = json.load(sys.stdin)[0]
except Exception:
    sys.exit(0)
def md(t):  # 2026-11-08T17:00:00+09:00 → (月, 日, 時)
    return int(t[5:7]), int(t[8:10]), int(t[11:13])
ts = d["timeSeries"]
def pick(areas):
    return next((a for a in areas if a["area"]["code"] == c10), areas[0])
w = pick(ts[0]["areas"])
m, dd, h = md(d["reportDatetime"])
office_name = d["publishingOffice"]
src = "気象庁" if office_name == "気象庁" else f"気象庁 {office_name}"
out = [f"{src} {m}月{dd}日{h}時発表"]
days = []
for t, s in zip(ts[0]["timeDefines"], w.get("weathers", [])):
    mm, d2, _ = md(t)
    days.append(f"{mm}月{d2}日 " + " ".join(s.split()))
out.append(w["area"]["name"] + "の天気: " + "、".join(days))
if len(ts) > 1:
    p = pick(ts[1]["areas"])
    pops = []
    for t, v in zip(ts[1]["timeDefines"], p.get("pops", [])):
        mm, d2, hh = md(t)
        pops.append(f"{mm}月{d2}日{hh}時から{v}%")
    if pops:
        out.append("降水確率（6時間ごと）: " + "、".join(pops))
if len(ts) > 2:
    areas = ts[2]["areas"]
    a = next((x for x in areas if x["area"]["name"] in point or point in x["area"]["name"]), areas[0])
    temps = []
    for t, v in zip(ts[2]["timeDefines"], a.get("temps", [])):
        mm, d2, hh = md(t)
        kind = "朝の最低" if hh == 0 else "日中の最高"
        temps.append(f"{mm}月{d2}日の{kind} {v}度")
    if temps:
        out.append(a["area"]["name"] + "の気温: " + "、".join(temps))
print("。".join(out) + "。")
' "$c10" "$point"
# 警報・注意報（1 日 3 回。時間帯 0: 5 時 10 分より前、1: 11 時 10 分より前、2: 17 時 10 分より前、3: その後）
[ "$c20s" = "-" ] && exit 0
now_m=$(( 10#$(date +%H) * 60 + 10#$(date +%M) ))
slot=3
[ $now_m -lt 1030 ] && slot=2
[ $now_m -lt 670 ] && slot=1
[ $now_m -lt 310 ] && slot=0
today="$(date +%Y-%m-%d)-$slot"
wf=""
[ -n "${DC_TRIAL:-}" ] && wf="$cache/jma-warn-$office-$(print -rn -- "$c20s" | cksum | cut -d' ' -f1).txt"
if [ -n "$wf" ] && [ -s "$wf" ] && [ "$(head -1 "$wf")" = "$today" ]; then
  tail -n +2 "$wf"
  exit 0
fi
wj=$(curl -sS -m 12 -A "$UA" "$BASE/warning/data/r8/$office.json" 2>/dev/null) || exit 0
line=$(print -r -- "$wj" | /usr/bin/python3 -I -c '
import json, sys, time
codes = sys.argv[1].split(",")
# 気象庁の警報・注意報のページ（bosai/warning/）の表から。2026 年からの形（レベルつき）
NAMES = {
    "33": "大雨特別警報", "43": "レベル4大雨危険警報", "03": "レベル3大雨警報", "10": "レベル2大雨注意報",
    "39": "土砂災害特別警報", "49": "レベル4土砂災害危険警報", "09": "レベル3土砂災害警報", "29": "レベル2土砂災害注意報",
    "38": "高潮特別警報", "48": "レベル4高潮危険警報", "08": "レベル3高潮警報", "19": "レベル2高潮注意報",
    "35": "暴風特別警報", "05": "暴風警報", "15": "強風注意報",
    "32": "暴風雪特別警報", "02": "暴風雪警報", "13": "風雪注意報",
    "36": "大雪特別警報", "06": "大雪警報", "12": "大雪注意報",
    "37": "波浪特別警報", "07": "波浪警報", "16": "波浪注意報",
    "14": "雷注意報", "17": "融雪注意報", "20": "濃霧注意報", "21": "乾燥注意報", "22": "なだれ注意報",
    "23": "低温注意報", "24": "霜注意報", "25": "着氷注意報", "26": "着雪注意報",
}
OFF = ("解除", "発表警報・注意報はなし")
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(0)
found = {}  # 名前 → それが出ている区の数
seen = 0
for x in d if isinstance(d, list) else [d]:
    for it in x.get("warning", {}).get("class20Items", []):
        if it.get("areaCode") not in codes:
            continue
        seen += 1
        for k in it.get("kinds", []):
            c, st = k.get("code"), k.get("status", "")
            if c and st not in OFF:
                n = NAMES.get(c, f"警報・注意報（番号 {c}）")
                found.setdefault(n, set()).add(it["areaCode"])
if not seen:
    sys.exit(0)
t = time.localtime()
when = f"{t.tm_mon}月{t.tm_mday}日{t.tm_hour}時に確かめたもの。その後に出たものは分からない"
if found:
    parts = [n if len(a) == len(codes) else f"{n}（一部）" for n, a in found.items()]
    body = "、".join(parts)
else:
    body = "出ていない"
print(f"警報・注意報（{when}）: {body}。")
' "$c20s")
[ -z "$line" ] && exit 0
print -r -- "$line"
[ -n "$wf" ] && { print -r -- "$today"; print -r -- "$line"; } > "$wf.tmp" && mv "$wf.tmp" "$wf"
exit 0
