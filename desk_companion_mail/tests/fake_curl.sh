#!/bin/sh
# r43: テスト用の偽の curl（ネットワークに出ない）。同じフォルダの msgs/<UID>.eml を IMAP の応答の形で返す。
# argv と標準入力を記録する。exit に数があればその終了コードで終わる（67 認証の失敗、28 時間切れ、6/7 ネットワーク）。
# r106: EXAMINE は `* n EXISTS` も返す。no_uidnext があれば UIDNEXT を返さない。`UID SEARCH UID a:b`（両端あり）も受ける。
D=$(dirname "$0")
for a in "$@"; do printf '%s\n' "$a" >> "$D/argv.log"; done
echo "--" >> "$D/argv.log"
cat > "$D/stdin.cur"
cat "$D/stdin.cur" >> "$D/stdin.log"
if [ -f "$D/exit" ]; then c=$(cat "$D/exit"); if [ "$c" != 0 ]; then exit "$c"; fi; fi
if [ -f "$D/garbage" ]; then cat "$D/garbage"; exit 0; fi
max=0
cnt=0
for f in "$D"/msgs/*.eml; do
  [ -f "$f" ] || continue
  n=$(basename "$f" .eml)
  cnt=$((cnt + 1))
  [ "$n" -gt "$max" ] && max=$n
done
sed -n 's/^request = "\(.*\)"$/\1/p' "$D/stdin.cur" | while IFS= read -r r; do
  case "$r" in
    "EXAMINE "*)
      printf '* FLAGS (\\Seen)\r\n* %s EXISTS\r\n* OK [UIDVALIDITY %s] ok\r\n' "$cnt" "$(cat "$D/uidvalidity")"
      [ -f "$D/no_uidnext" ] || printf '* OK [UIDNEXT %s] ok\r\n' "$((max + 1))" ;;
    "UID SEARCH UID "*":*")
      a=$(echo "$r" | sed 's/UID SEARCH UID \([0-9]*\):\*/\1/')
      out=""
      for f in "$D"/msgs/*.eml; do
        [ -f "$f" ] || continue
        n=$(basename "$f" .eml)
        [ "$n" -ge "$a" ] && out="$out $n"
      done
      # IMAP の決まり: n:* は n が最大より大きくても最大の 1 通を返す
      [ -z "$out" ] && [ "$max" -gt 0 ] && out=" $max"
      printf '* SEARCH%s\r\n' "$out" ;;
    "UID SEARCH UID "*:*)
      a=$(echo "$r" | sed 's/UID SEARCH UID \([0-9]*\):\([0-9]*\)/\1/')
      b=$(echo "$r" | sed 's/UID SEARCH UID \([0-9]*\):\([0-9]*\)/\2/')
      out=""
      for f in "$D"/msgs/*.eml; do
        [ -f "$f" ] || continue
        n=$(basename "$f" .eml)
        [ "$n" -ge "$a" ] && [ "$n" -le "$b" ] && out="$out $n"
      done
      printf '* SEARCH%s\r\n' "$out" ;;
    "UID FETCH "*)
      n=$(echo "$r" | sed 's/UID FETCH \([0-9]*\) .*/\1/')
      lim=$(echo "$r" | sed 's/.*<0\.\([0-9]*\)>.*/\1/')
      f="$D/msgs/$n.eml"
      if [ -f "$f" ]; then
        head -c "$lim" "$f" > "$D/part.tmp"
        len=$(wc -c < "$D/part.tmp" | tr -d ' ')
        printf '* 1 FETCH (UID %s BODY[]<0> {%s}\r\n' "$n" "$len"
        cat "$D/part.tmp"
        printf ')\r\n'
        rm -f "$D/part.tmp"
      fi ;;
    *) echo "UNEXPECTED" >> "$D/unexpected.log" ;;
  esac
done
exit 0
