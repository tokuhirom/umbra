#!/usr/bin/env python3
"""16 ドットの PCF フォントを umbra-draw の形式 (UMF1) にする。

使い方:
  build-font.py <全角 jisx0208.pcf.gz> <英数字 iso8859-1.pcf.gz> <半角カナ jisx0201.pcf.gz> <出力先>
"""

import gzip
import struct
import sys

HEIGHT = 16

# EUC-JP の対応表と、Mozc の辞書や Windows 由来の文章が使う符号位置の違いを埋める
ALIASES = {
    "〜": "～",
    "−": "－",
    "―": "—",
    "‖": "∥",
    "¢": "￠",
    "£": "￡",
    "¬": "￢",
}


def load_pcf(path):
    """{文字コード: (幅, 各行のビット)} を返す。"""
    data = gzip.open(path).read()
    if data[:4] != b"\1fcp":
        sys.exit(f"{path}: PCF ではありません")
    (count,) = struct.unpack_from("<I", data, 4)
    tables = {}
    for i in range(count):
        kind, fmt, _, offset = struct.unpack_from("<4I", data, 8 + 16 * i)
        tables[kind] = (fmt, offset)

    def read(kind, at, form):
        fmt, offset = tables[kind]
        return struct.unpack_from((">" if fmt & 4 else "<") + form, data, offset + at)

    accelerators, metrics, bitmaps, encodings = 2, 4, 8, 32
    ascent, descent = read(accelerators, 12, "2i")
    if ascent + descent != HEIGHT:
        sys.exit(f"{path}: 高さが {HEIGHT} ドットではありません")
    if not tables[metrics][0] & 0x100 or not tables[bitmaps][0] & 8:
        sys.exit(f"{path}: 対応していない PCF の形式です")
    (glyph_count,) = read(bitmaps, 4, "I")
    offsets = read(bitmaps, 8, f"{glyph_count}I")
    bits_at = tables[bitmaps][1] + 8 + 4 * glyph_count + 16
    pad = 1 << (tables[bitmaps][0] & 3)

    low0, low1, high0, high1 = read(encodings, 4, "4H")
    columns = low1 - low0 + 1
    glyphs = {}
    for i, glyph in enumerate(read(encodings, 14, f"{columns * (high1 - high0 + 1)}H")):
        if glyph == 0xFFFF:
            continue
        left, right, width, up, down = (b - 0x80 for b in read(metrics, 6 + 5 * glyph, "5B"))
        ink = right - left
        stride = -(-ink // (8 * pad)) * pad
        rows = [0] * HEIGHT
        for y in range(up + down):
            at = bits_at + offsets[glyph] + y * stride
            line = int.from_bytes(data[at : at + stride], "big") >> (stride * 8 - ink)
            rows[ascent - up + y] = line << (width - left - ink)
        glyphs[(high0 + i // columns) << 8 | (low0 + i % columns)] = (width, rows)
    return glyphs


def main():
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    half, full = {}, {}
    for code, (width, rows) in load_pcf(sys.argv[1]).items():
        assert width == 16
        char = bytes([code >> 8 | 0x80, code & 0xFF | 0x80]).decode("euc_jp")
        for c in {char, ALIASES.get(char, char)}:
            full[ord(c)] = b"".join(row.to_bytes(2, "big") for row in rows)
    # JIS X 0201 では \\ と ~ が円記号と上線なので、英数字は別のファイルから取る
    for path, first, last, base in (
        (sys.argv[2], 0x20, 0x7E, 0x20),
        (sys.argv[3], 0xA1, 0xDF, 0xFF61),
    ):
        for code, (width, rows) in load_pcf(path).items():
            if first <= code <= last:
                assert width == 8
                half[code - first + base] = bytes(rows)
    with open(sys.argv[4], "wb") as out:
        out.write(b"UMF1" + struct.pack("<2H", len(half), len(full)))
        for table in (half, full):
            out.write(struct.pack(f"<{len(table)}H", *sorted(table)))
        for table in (half, full):
            out.write(b"".join(table[c] for c in sorted(table)))
    print(f"半角 {len(half)} 字、全角 {len(full)} 字")


if __name__ == "__main__":
    main()
