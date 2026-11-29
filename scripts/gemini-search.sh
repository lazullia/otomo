#!/bin/zsh
set -u
umask 077
q="${1:-}"
[ -z "$q" ] && exit 0
T="${DC_TRIAL:-$HOME/desk-companion}"
BIN="${GEMINI_SEARCH_BIN:-$T/app-target/release/gemini-search}"
export GEMINI_SEARCH_KEY_FILE="${GEMINI_SEARCH_KEY_FILE:-$T/secrets/gemini-api-key}"
export GEMINI_SEARCH_STATE="${GEMINI_SEARCH_STATE:-$T/gemini-search}"
if [ -x "$BIN" ] && [ -f "$GEMINI_SEARCH_KEY_FILE" ]; then
  mkdir -p -m 700 "$GEMINI_SEARCH_STATE"
  out=$("$BIN" "$q" 2>>"$GEMINI_SEARCH_STATE/err.log")
  if [ -n "$out" ]; then
    print -r -- "$out"
    exit 0
  fi
fi
[ "${GEMINI_SEARCH_FALLBACK:-1}" = "0" ] && exit 0
exec "${0:A:h}/web-search.sh" "$q"
