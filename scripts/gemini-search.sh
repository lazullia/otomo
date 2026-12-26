#!/bin/zsh -f
set -u
umask 077
q="${1:-}"
[ -z "$q" ] && exit 0
S="${0:A:h}"
T="${DC_TRIAL:-$HOME/desk-companion}"
BIN="${GEMINI_SEARCH_BIN:-$T/app-target/release/gemini-search}"
export GEMINI_SEARCH_KEY_FILE="${GEMINI_SEARCH_KEY_FILE:-$T/secrets/gemini-api-key}"
export GEMINI_SEARCH_STATE="${GEMINI_SEARCH_STATE:-$T/gemini-search}"
if [ -n "${GEMINI_SEARCH_KB:-}" ] && [ ! -d "$GEMINI_SEARCH_KB" ]; then
  unset GEMINI_SEARCH_KB
fi
mkdir -p -m 700 "$GEMINI_SEARCH_STATE" 2>/dev/null

if [ -z "${DC_RESEARCH_SANDBOXED:-}" ] && [ "${GEMINI_SEARCH_SANDBOX:-1}" != "0" ]; then
  SB=/usr/bin/sandbox-exec
  if [ ! -x "$SB" ]; then
    print -r -- "sandbox-exec が無いので調べない" >>"$GEMINI_SEARCH_STATE/err.log"
    exit 0
  fi
  NOTES="${GEMINI_SEARCH_NOTES:-$GEMINI_SEARCH_STATE}"
  KB_DIR="${GEMINI_SEARCH_KB:-$S}"
  mkdir -p -m 700 "$NOTES" "$GEMINI_SEARCH_STATE/tmp" 2>/dev/null
  pass=(HOME="$HOME" PATH=/usr/bin:/bin LANG="${LANG:-ja_JP.UTF-8}" DC_RESEARCH_SANDBOXED=1 DC_TRIAL="$T"
    GEMINI_SEARCH_BIN="${BIN:A}" GEMINI_SEARCH_KEY_FILE="${GEMINI_SEARCH_KEY_FILE:A}" GEMINI_SEARCH_STATE="${GEMINI_SEARCH_STATE:A}"
    TMPDIR="${GEMINI_SEARCH_STATE:A}/tmp/")
  [ -n "${GEMINI_SEARCH_KB:-}" ] && pass+=("GEMINI_SEARCH_KB=${GEMINI_SEARCH_KB:A}")
  for k in GEMINI_SEARCH_NOTES GEMINI_SEARCH_MODEL GEMINI_SEARCH_DAILY_MAX GEMINI_SEARCH_TIMEOUT_S GEMINI_SEARCH_THINKING GEMINI_SEARCH_FALLBACK; do
    [ -n "${(P)k:-}" ] && pass+=("$k=${(P)k}")
  done
  exec /usr/bin/env -i "${pass[@]}" "$SB" -f "$S/research.sb" \
    -D BIN="${BIN:A}" -D KEY_FILE="${GEMINI_SEARCH_KEY_FILE:A}" \
    -D STATE="${GEMINI_SEARCH_STATE:A}" -D NOTES="${NOTES:A}" -D SCRIPTS="$S" -D KB="${KB_DIR:A}" \
    /bin/zsh -f "$S/gemini-search.sh" "$q"
fi

if [ -x "$BIN" ] && { [ -f "$GEMINI_SEARCH_KEY_FILE" ] || [ -n "${GEMINI_SEARCH_KB:-}" ]; }; then
  out=$("$BIN" "$q" 2>>"$GEMINI_SEARCH_STATE/err.log")
  if [ -n "$out" ]; then
    print -r -- "$out"
    exit 0
  fi
fi
[ "${GEMINI_SEARCH_FALLBACK:-1}" = "0" ] && exit 0
exec /bin/zsh -f "$S/web-search.sh" "$q"
