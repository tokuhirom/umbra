#!/usr/bin/env bash
# Web 版の配布物一式を作る。使い方: tools/build-web.sh [出力先 (既定 target/web)]
set -euo pipefail

plans=(2000000:512 6500000:512 10000000:1024)

out=$(realpath -m "${1:-target/web}")
cd "$(dirname "$0")/.."

mozc=target/mozc
cargo build --release --locked --target wasm32-unknown-unknown -p umbra-web

mkdir -p "$out/licenses"
tools/build-dict.sh "$out/dict" "${plans[@]}"
cp crates/umbra-web/www/* target/wasm32-unknown-unknown/release/umbra_web.wasm "$out/"
cp LICENSE "$out/licenses/umbra.txt"
cp "$mozc/LICENSE" "$out/licenses/mozc.txt"
cp "$mozc/src/data/dictionary_oss/README.txt" "$out/licenses/mozc-dictionary.txt"
