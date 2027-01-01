#!/usr/bin/env bash
# 配布するファームウェア一式を作る。使い方: tools/package-firmware.sh [出力先 (既定 target/firmware)]
set -euo pipefail

out=$(realpath -m "${1:-target/firmware}")
cd "$(dirname "$0")/.."

mkdir -p "$out"
tools/build-dict.sh target/dict 2000000:512
tools/pico.py uf2 --dict target/dict/2000000-512.umd -o "$out/umbra.uf2"
tools/pico.py uf2 --check -o "$out/umbra-check.uf2"
tools/pico.py uf2 --solo --dict target/dict/2000000-512.umd -o "$out/umbra-solo.uf2"
# 止まった場所を調べるときに使う (tools/pico.py where --elf)
cp "${CARGO_TARGET_DIR:-firmware/pico/target}/thumbv8m.main-none-eabihf/release/umbra" "$out/umbra.elf"
tools/firmware-licenses.py > "$out/LICENSES.txt"
ls -l "$out"
