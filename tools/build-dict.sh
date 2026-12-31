#!/usr/bin/env bash
# 決まった版の Mozc から辞書を作る。使い方: tools/build-dict.sh <出力先> <大きさ:組の数>...
# 元データは target/mozc に残る。
set -euo pipefail

mozc_commit=83e3c2bc7dd937cdfaeefc12dffce68a1e4a58bb

out=$(realpath -m "$1")
shift
cd "$(dirname "$0")/.."

mozc=target/mozc
if [ "$(git -C "$mozc" rev-parse HEAD 2>/dev/null)" != "$mozc_commit" ]; then
  rm -rf "$mozc"
  git init -q "$mozc"
  git -C "$mozc" sparse-checkout set --no-cone /LICENSE /src/data/dictionary_oss/
  git -C "$mozc" fetch -q --depth 1 --filter=blob:none https://github.com/google/mozc "$mozc_commit"
  git -C "$mozc" checkout -q FETCH_HEAD
fi

mkdir -p "$out"
cargo run --release --locked -p umbra-dictgen -- build "$mozc/src/data/dictionary_oss" "$out" "$@"
