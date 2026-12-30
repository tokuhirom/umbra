#!/usr/bin/env python3
"""評価用コーパスを「読み<TAB>正解1<TAB>正解2...」の TSV に直す。

    prepare-eval.py gsd ja_gsd-ud-*.conllu > gsd.tsv
    prepare-eval.py ajimee evaluation_items.json > ajimee.tsv

コーパスは CC BY-SA なので、入力も出力もリポジトリには入れない。
"""
import csv
import json
import re
import sys

PUNCT = {",": "、", ".": "。", "，": "、", "．": "。", "?": "？", "!": "！"}
OK = re.compile(r"[ぁ-ゖァ-ヺー一-鿿々〆ヶ、。「」『』・？！]+")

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
        if i < len(base) and (c == "ー" and base[i] in "あいうえお" or c + base[i] in ("ずづ", "じぢ")):
            out[i] = base[i]
    # 送り仮名は表記のほうが正しい
    n = 0
    while n < len(form) and is_hira(form[-1 - n]):
        n += 1
    if n:
        out[-n:] = form[-n:]
    out = "".join(out)
    return None if not out or "ー" in out else out


def gsd(paths):
    for path in paths:
        for sentence in open(path, encoding="utf-8").read().split("\n\n"):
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


def ajimee(paths):
    for path in paths:
        for item in json.load(open(path, encoding="utf-8")):
            yield hira(item["input"]), item["expected_output"]


for kana, expected in {"gsd": gsd, "ajimee": ajimee}[sys.argv[1]](sys.argv[2:]):
    print(kana, *expected, sep="\t")
