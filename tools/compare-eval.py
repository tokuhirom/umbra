#!/usr/bin/env python3
"""`umbra-dictgen eval` の出力を集計し、95% 信頼区間と、先頭のファイルとの差を出す。

    compare-eval.py 基準.tsv 比較.tsv...

信頼区間はブートストラップ法 (2,000 回、乱数は固定)。同じ文から切り出した区切りは互いに
似ているので、続く 10 件をひとまとまりとして抽出する。差は同じ標本どうしで取る。

CER は正解 1 件ごとの「編集距離 / 正解の文字数」の平均 (AJIMEE-Bench の MinCER と同じ定義)。
"""
import random
import sys

BLOCK = 10
ROUNDS = 2000
GRADES = ["Exact", "Kana", "Left", "Extra", "Wrong"]


def distance(a, b):
    row = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        diagonal, row[0] = row[0], i
        for j, y in enumerate(b, 1):
            diagonal, row[j] = row[j], min(row[j] + 1, row[j - 1] + 1, diagonal + (x != y))
    return row[-1]


def load(path):
    """1 件ごとの [CER, Exact, Kana, Left, Extra, Wrong]"""
    rows = []
    for line in open(path, encoding="utf-8"):
        _, output, grade, *expected = line.rstrip("\n").split("\t")
        cer = 0 if grade == "Exact" else min(distance(e, output) / len(e) for e in expected)
        rows.append([cer] + [grade == g for g in GRADES])
    return rows


def blocks(rows):
    return [
        [sum(column) for column in zip(*rows[i : i + BLOCK])] + [len(rows[i : i + BLOCK])]
        for i in range(0, len(rows), BLOCK)
    ]


def rates(blocks, picks):
    total = [sum(column) for column in zip(*(blocks[i] for i in picks))]
    return [100 * t / total[-1] for t in total[:-1]]


def interval(values):
    values = sorted(values)
    return values[int(ROUNDS * 0.025)], values[int(ROUNDS * 0.975)]


def main(paths):
    data = {path: blocks(load(path)) for path in paths}
    count = len(data[paths[0]])
    assert all(len(b) == count for b in data.values()), "件数の違う結果は比べられない"
    rng = random.Random(0)
    picks = [rng.choices(range(count), k=count) for _ in range(ROUNDS)]
    base = [rates(data[paths[0]], p) for p in picks]
    print("結果", "CER", *GRADES, sep="\t")
    for path in paths:
        point = rates(data[path], range(count))
        sampled = [rates(data[path], p) for p in picks]
        cells = []
        for i, value in enumerate(point):
            low, high = interval([s[i] for s in sampled])
            cells.append(f"{value:.1f} [{low:.1f}, {high:.1f}]")
        print(path, *cells, sep="\t")
        if path != paths[0]:
            cells = []
            for i in range(len(point)):
                low, high = interval([s[i] - b[i] for s, b in zip(sampled, base)])
                cells.append(f"{low:+.1f}..{high:+.1f}")
            print("  基準との差", *cells, sep="\t")


main(sys.argv[1:])
