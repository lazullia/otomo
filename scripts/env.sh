export CARGO_HOME="${DC_TRIAL:-$HOME/desk-companion}/.cargo"
export RUSTUP_HOME="${DC_TRIAL:-$HOME/desk-companion}/.rustup"
export PATH="$CARGO_HOME/bin:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin"
# 2026-12-07 backlog#23: MeCab をソースから作った置き場があれば、しおり（夜間の話題の区切り）にリンクする（無いと毎晩「MeCab が無い」で見送る）
if [ -f "${DC_TRIAL:-$HOME/desk-companion}/vendor/mecab-prefix/lib/libmecab.a" ]; then
  export SHIORI_MECAB_PREFIX="${DC_TRIAL:-$HOME/desk-companion}/vendor/mecab-prefix"
fi
