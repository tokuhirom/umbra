#!/usr/bin/env python3
"""ファームウェアに入っているものの著作権表示とライセンスを、1 つの文書にまとめて標準出力に書く。

Python の標準ライブラリだけで動く。先に tools/build-dict.sh で Mozc の元データを取っておく。
"""

import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIRMWARE = ROOT / "firmware/pico"
TARGET = "thumbv8m.main-none-eabihf"
MOZC = ROOT / "target/mozc"
# KotoOS (画面の初期化の値の出どころ) と、ライセンスの全文を同梱していないクレートに使う
MIT = (ROOT / "LICENSE").read_text().split("\n\n", 2)[2]

BSD_3 = """Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
   disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following
   disclaimer in the documentation and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote products
   derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF
THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""
# ライセンスの全文がなく、著作権者がソースの中 (SVD とアセンブラ) にだけ書いてあるクレート
BSD_3_HOLDERS = {
    "rp-pac": "Copyright (c) 2024 Raspberry Pi Ltd.",
    "rp2040-boot2": "Copyright (c) 2019-2021 Raspberry Pi (Trading) Ltd.",
}


def run(*command):
    return subprocess.run(command, cwd=FIRMWARE, check=True, capture_output=True, text=True).stdout


def linked():
    """組み込まれるクレートの (名前, 版)。ビルド中だけ動く手続きマクロは除く。"""
    tree = run("cargo", "tree", "--locked", "--target", TARGET, "-e", "normal,no-proc-macro", "--prefix", "none")
    return {tuple(line.split()[:2]) for line in tree.splitlines()}


def notice(package):
    """クレートのライセンスの本文。どれかを選べるときは MIT にする。"""
    folder = pathlib.Path(package["manifest_path"]).parent
    choices = re.split(r" OR |/", (package["license"] or "").replace(" / ", "/"))
    files = sorted(
        path for path in folder.iterdir() if re.match(r"(un)?licen[cs]e|copying|notice", path.name, re.I)
    )
    if "MIT" in choices:
        mit = [path for path in files if "mit" in path.name.lower()] or [
            path for path in files if "Permission is hereby granted" in path.read_text()
        ]
        if mit:
            return "\n\n".join(path.read_text().strip() for path in mit)
        authors = ", ".join(package["authors"]) or f"the {package['name']} contributors"
        return f"MIT License\n\nCopyright (c) {authors}\n\n{MIT}".strip()
    if package["license"] == "BSD-3-Clause" and package["name"] in BSD_3_HOLDERS and not files:
        return f"{BSD_3_HOLDERS[package['name']]}\n\n{BSD_3}"
    if not files:
        sys.exit(f"{package['name']} {package['version']} ({package['license']}) のライセンスの本文がありません")
    return "\n\n".join(path.read_text().strip() for path in files)


def main():
    wanted = linked()
    packages = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1"))["packages"]
    texts = {}
    for package in packages:
        ours = package["source"] is None
        if (package["name"], f"v{package['version']}") in wanted and not ours:
            name = f"{package['name']} {package['version']}"
            if package["name"] == "cyw43-firmware":
                # クレートの作者ではなく、中身の権利者のライセンスが付いている
                folder = pathlib.Path(package["manifest_path"]).parent
                radio = next(folder.rglob("LICENSE-permissive-binary-license-1.0.txt")).read_text()
                # 配布元で文字化けした引用符
                radio = re.sub("\N{REPLACEMENT CHARACTER}", '"', radio)
            else:
                texts.setdefault(notice(package), []).append(name)

    dictionary = (MOZC / "src/data/dictionary_oss/README.txt").read_text()
    sections = [
        ("Umbra", (ROOT / "LICENSE").read_text()),
        ("東雲フォント", (ROOT / "crates/umbra-draw/fonts/README.md").read_text()),
        ("変換辞書 (Mozc)", (MOZC / "LICENSE").read_text()),
        ("変換辞書 (IPAdic、沖縄辞書)", dictionary),
        ("画面の初期化の値 (KotoOS)", f"MIT License\n\nCopyright (c) 2026 Siska-Tech Lab.\n\n{MIT}"),
        ("無線チップ用のファームウェアと設定値 (Infineon)", radio),
        ("Rust の標準ライブラリ", f"MIT License\n\nCopyright (c) The Rust Project Contributors\n\n{MIT}"),
    ]
    sections += [(", ".join(sorted(names)), text) for text, names in sorted(texts.items(), key=lambda t: t[1])]
    print("Umbra のファームウェアに入っているものの著作権表示とライセンス")
    for title, text in sections:
        print(f"\n{'=' * 78}\n{title}\n{'=' * 78}\n\n{text.strip()}")


if __name__ == "__main__":
    main()
