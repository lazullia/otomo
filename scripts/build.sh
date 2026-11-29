#!/bin/zsh
# 作る・テスト・clippy（workspace 全体）。作ったものは試しの場所の app-target/ に置く（ソースの置き場には作らない）。
# 引数に Rust の版を渡すと、その版で app-target-<版>/ に作る（最低の版 1.89.0 の確かめ用。既定 1.89.0）。
cd "$(dirname "$0")/.."
T=${DC_TRIAL:-$HOME/desk-companion}
. "$(dirname "$0")/env.sh"
export CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback
TC=${1:-1.89.0}
export CARGO_TARGET_DIR=$T/app-target${1:+-$TC}
echo "Rust $TC → $CARGO_TARGET_DIR"
rustup run $TC cargo test --release --offline --workspace 2>&1 | grep -E "Running unittests|test result|FAILED|panicked|^error"
rustup run $TC cargo clippy --release --offline --workspace --all-targets 2>&1 | grep -E "^(warning|error)|Finished"
rustup run $TC cargo build --release --offline 2>&1 | grep -E "^(warning|error)|Finished"
