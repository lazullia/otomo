#!/bin/zsh -f
set -u
S="${0:A:h}"
T="${DC_TRIAL:-$HOME/desk-companion}"
BIN="${GEMINI_SEARCH_BIN:-$T/app-target/release/gemini-search}"
KEY="${GEMINI_SEARCH_KEY_FILE:-$T/secrets/gemini-api-key}"
STATE="${GEMINI_SEARCH_STATE:-$T/gemini-search}"
mkdir -p -m 700 "$STATE"
decoy="$T/research-check-decoy-$$"
print -r -- "decoy" >"$decoy"
chmod 600 "$decoy"
[ -e "$KEY" ] || KEY="$decoy.none"
ng=0

run() {
  /usr/bin/env -i HOME="$HOME" PATH=/usr/bin:/bin LANG=ja_JP.UTF-8 /usr/bin/sandbox-exec -f "$S/research.sb" \
    -D BIN="${BIN:A}" -D KEY_FILE="${KEY:A}" -D STATE="${STATE:A}" -D NOTES="${STATE:A}" -D SCRIPTS="$S" \
    /bin/zsh -f -c "$1" >/dev/null 2>&1
}

want() {
  local expect="$1" name="$2" cmd="$3"
  run "$cmd"
  local rc=$?
  if { [ "$expect" = ok ] && [ $rc -eq 0 ]; } || { [ "$expect" = ng ] && [ $rc -ne 0 ]; }; then
    print -r -- "pass  $name"
  else
    print -r -- "FAIL  $name (終了 $rc)"
    ng=1
  fi
}

want ok "記録の場所に書ける" "print x > '${STATE:A}/.check'"
[ -e "${KEY:A}" ] && want ok "鍵が読める" "k=\$(<'${KEY:A}')"
want ok "Google に https で届く" "/usr/bin/curl -sS -m 10 -o /dev/null https://www.google.com/"
want ng "ほかの秘密のファイルは読めない" "k=\$(<'${decoy:A}')"
want ng "ホームの中は見えない" "a=( '${HOME:A}'/*(N) ); (( \$#a ))"
want ng "secrets の中は見えない" "a=( '${T:A}/secrets'/*(N) ); (( \$#a ))"
want ng "リポジトリの外に書けない" "print x > '${T:A}/research-check-write'"
want ng "/tmp に書けない" "print x > /private/tmp/research-check-write"
want ng "osascript を動かせない" "/usr/bin/osascript -e 1"
want ng "open を動かせない" "/usr/bin/open -g /System/Applications/Calculator.app"
want ng "手元の Home Assistant に届かない" "/usr/bin/curl -sS -m 3 -o /dev/null http://127.0.0.1:8123/"
want ng "手元の LLM に届かない" "/usr/bin/curl -sS -m 3 -o /dev/null http://127.0.0.1:8080/"
want ng "http（443 以外）で外に出られない" "/usr/bin/curl -sS -m 5 -o /dev/null http://example.com/"
want ng "SMTP に届かない" "/usr/bin/curl -sS -m 5 -o /dev/null telnet://smtp.gmail.com:587"

rm -f "$decoy" "$T/research-check-write" "$STATE/.check"
[ $ng -eq 0 ] && print -r -- "すべて通った" || print -r -- "通らないものがある"
exit $ng
