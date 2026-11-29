#!/bin/sh
# r166: MeCab を公式ソースから作り、unidic-lite の辞書を取る。
# Python の wheel に入っている libmecab.dylib は使わない。
# 成果物は vendor/ に置き、リポジトリには入れない。
set -eu
ROOT="$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)"
PREFIX="${SHIORI_MECAB_PREFIX:-$ROOT/vendor/mecab-prefix}"
SRC="${SHIORI_MECAB_SRC:-$ROOT/vendor/src/mecab}"
DIC_PREFIX="${SHIORI_UNIDIC_DIR:-$ROOT/vendor/unidic-lite}"
MECAB_URL="${MECAB_URL:-https://github.com/taku910/mecab/archive/refs/heads/master.tar.gz}"
# polm/unidic-lite のソース（辞書のみ使う。Python パッケージの拡張は使わない）
UNIDIC_URL="${UNIDIC_URL:-https://github.com/polm/unidic-lite/archive/refs/heads/master.tar.gz}"

mkdir -p "$ROOT/vendor/src"
if [ ! -f "$PREFIX/lib/libmecab.a" ] && [ ! -f "$PREFIX/lib/libmecab.dylib" ]; then
  if [ ! -d "$SRC/mecab" ]; then
    echo "MeCab のソースを取っています…"
    tmp="$(mktemp -t mecab-src.XXXXXX.tar.gz)"
    curl -L --fail -o "$tmp" "$MECAB_URL"
    rm -rf "$ROOT/vendor/src/mecab-extract"
    mkdir -p "$ROOT/vendor/src/mecab-extract"
    tar -xzf "$tmp" -C "$ROOT/vendor/src/mecab-extract"
    rm -f "$tmp"
    inner="$(find "$ROOT/vendor/src/mecab-extract" -maxdepth 2 -type d -name mecab | head -n 1)"
    if [ -z "$inner" ]; then
      echo "MeCab のソースの中に mecab/ がありません" >&2
      exit 1
    fi
    rm -rf "$SRC"
    mkdir -p "$(dirname "$SRC")"
    mv "$inner" "$SRC"
    rm -rf "$ROOT/vendor/src/mecab-extract"
  fi
  echo "MeCab を $PREFIX に作ります…"
  cd "$SRC"
  if [ ! -f ./configure ]; then
    echo "configure がありません" >&2
    exit 1
  fi
  ./configure --prefix="$PREFIX" --enable-static --disable-shared --with-charset=utf8
  make -j"$(sysctl -n hw.ncpu 2>/dev/null || echo 2)"
  make install
  echo "MeCab を入れました: $PREFIX"
else
  echo "MeCab は既にあります: $PREFIX"
fi

if [ ! -f "$DIC_PREFIX/sys.dic" ]; then
  echo "unidic-lite の辞書を取っています（ライブラリは使いません）…"
  tmp="$(mktemp -t unidic.XXXXXX.tar.gz)"
  curl -L --fail -o "$tmp" "$UNIDIC_URL"
  rm -rf "$ROOT/vendor/src/unidic-extract"
  mkdir -p "$ROOT/vendor/src/unidic-extract"
  tar -xzf "$tmp" -C "$ROOT/vendor/src/unidic-extract"
  rm -f "$tmp"
  dic="$(find "$ROOT/vendor/src/unidic-extract" -type d -name dicdir | head -n 1)"
  if [ -z "$dic" ] || [ ! -f "$dic/sys.dic" ]; then
    echo "unidic-lite の dicdir が見つかりません" >&2
    exit 1
  fi
  mkdir -p "$(dirname "$DIC_PREFIX")"
  rm -rf "$DIC_PREFIX"
  cp -R "$dic" "$DIC_PREFIX"
  if [ ! -f "$DIC_PREFIX/mecabrc" ]; then
    printf 'dicdir = %s\n' "$DIC_PREFIX" > "$DIC_PREFIX/mecabrc"
  fi
  rm -rf "$ROOT/vendor/src/unidic-extract"
  echo "辞書を入れました: $DIC_PREFIX"
else
  echo "辞書は既にあります: $DIC_PREFIX"
fi
