#!/usr/bin/env python3
"""評価用コーパスを「読み<TAB>正解1<TAB>正解2...」の TSV に直す。

    prepare-eval.py gsd-tune <UD_Japanese-GSD> > tune.tsv   設定の調整用
    prepare-eval.py gsd-test <UD_Japanese-GSD> > test.tsv   最終評価用
    prepare-eval.py ajimee evaluation_items.json > ajimee.tsv

コーパスは CC BY-SA なので、入力も出力もリポジトリには入れない。
"""
import csv
import json
import re
import sys
from pathlib import Path

PUNCT = {",": "、", ".": "。", "，": "、", "．": "。", "?": "？", "!": "！"}
OK = re.compile(r"[ぁ-ゖァ-ヺー一-鿿々〆ヶ、。「」『』・？！]+")

# train のうち、ここから後ろを調整に使う
CUT = 4800
BREAK = r"[、。「」『』・？！]"


def hira(s):
    return "".join(chr(ord(c) - 0x60) if "ァ" <= c <= "ヶ" else c for c in s)


def is_hira(c):
    return "ぁ" <= c <= "ゖ"


def reading(form, base, pron):
    """活用形の発音 pron を、かな入力するときの綴りに直す。直せなければ None。"""
    h = hira(form)
    if re.fullmatch(r"[ぁ-ゖー、。「」『』・？！]+", h):
        return h
    out = list(hira(pron))
    base = hira(base)
    # 長音と「ぢ」「づ」は、語彙素の読みの同じ位置から綴りを借りる
    for i, c in enumerate(out):
        if i >= len(base):
            break
        if c == "ー" and base[i] in "あいうえお":
            out[i] = base[i]
        # 連濁した「付け」などは、語彙素の読みが清音になっている
        elif c + base[i] in ("ずづ", "ずつ"):
            out[i] = "づ"
        elif c + base[i] in ("じぢ", "じち"):
            out[i] = "ぢ"
        # 「言う」の発音は「ユー」
        elif i == 0 and c == "ゆ" and base == "いう":
            out[i] = "い"
    # 送り仮名は表記のほうが正しい
    n = 0
    while n < len(form) and is_hira(form[-1 - n]):
        n += 1
    if n:
        out[-n:] = form[-n:]
    out = "".join(out)
    return None if not out or "ー" in out else out


def gsd_sentences(root, split):
    """調整用は dev の全文と train の CUT 文目以降、最終評価用は test の全文と train の残り。"""
    root = Path(root)
    read = lambda part: (root / f"ja_gsd-ud-{part}.conllu").read_text("utf-8").strip().split("\n\n")
    train = read("train")
    return read("dev") + train[CUT:] if split == "tune" else read("test") + train[:CUT]


def gsd(root, split):
    for sentence in gsd_sentences(root, split):
        surface, kana = "", ""
        for line in sentence.splitlines():
            if line.startswith("#"):
                continue
            col = line.split("\t")
            form = "".join(PUNCT.get(c, c) for c in col[1])
            info = re.search(r"UnidicInfo=(.*)", col[9])
            f = next(csv.reader([info.group(1)])) if info else []
            r = reading(form, f[0], f[4]) if len(f) > 4 else None
            if r is None or not OK.fullmatch(form):
                surface = ""
                break
            surface += form
            kana += r
        # 実際の入力に近づけるため、句読点や括弧で切った 1 区切りを 1 件にする
        a, b = re.split(BREAK, kana), re.split(BREAK, surface)
        if surface and len(a) == len(b):
            yield from ((x, [y]) for x, y in zip(a, b) if y)


def ajimee(path):
    # 左文脈 (context_text) は使わない
    for item in json.loads(Path(path).read_text("utf-8")):
        yield hira(item["input"]), item["expected_output"]


COMMANDS = {
    "gsd-tune": lambda root: gsd(root, "tune"),
    "gsd-test": lambda root: gsd(root, "test"),
    "ajimee": ajimee,
}

if __name__ == "__main__":
    for kana, expected in COMMANDS[sys.argv[1]](sys.argv[2]):
        print(kana, *expected, sep="\t")
