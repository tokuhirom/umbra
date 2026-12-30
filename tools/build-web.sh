#!/usr/bin/env bash
# Web 版の配布物一式を作る。使い方: tools/build-web.sh [出力先 (既定 target/web)]
set -euo pipefail

mozc_commit=83e3c2bc7dd937cdfaeefc12dffce68a1e4a58bb
plans=(2000000:512 6500000:512 10000000:1024)

out=$(realpath -m "${1:-target/web}")
cd "$(dirname "$0")/.."

mozc=target/mozc
if [ "$(git -C "$mozc" rev-parse HEAD 2>/dev/null)" != "$mozc_commit" ]; then
  rm -rf "$mozc"
  git init -q "$mozc"
  git -C "$mozc" sparse-checkout set --no-cone /LICENSE /src/data/dictionary_oss/
  git -C "$mozc" fetch -q --depth 1 --filter=blob:none https://github.com/google/mozc "$mozc_commit"
  git -C "$mozc" checkout -q FETCH_HEAD
fi

cargo build --release --locked --target wasm32-unknown-unknown -p umbra-web

mkdir -p "$out/dict" "$out/licenses"
cargo run --release --locked -p umbra-dictgen -- build "$mozc/src/data/dictionary_oss" "$out/dict" "${plans[@]}"
cp crates/umbra-web/www/* target/wasm32-unknown-unknown/release/umbra_web.wasm "$out/"
cp LICENSE "$out/licenses/umbra.txt"
cp "$mozc/LICENSE" "$out/licenses/mozc.txt"
cp "$mozc/src/data/dictionary_oss/README.txt" "$out/licenses/mozc-dictionary.txt"
