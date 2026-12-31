#!/usr/bin/env python3
"""Pico 2 W 向けのファームウェアをビルドし、Flash と RAM の使用量を表にする (ADR 0019、0032)。

使い方: tools/measure-size.py [--base 比べる元のツリー]
"""

import argparse
import os
import pathlib
import struct
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIRMWARE = "firmware/pico"
RADIO = ("WIFI_FIRMWARE", "BT_FIRMWARE")

KIB = 1024
PROGRAM = 2048 * KIB  # memory.x の FLASH
RAM = 512 * KIB
STACK = 48 * KIB  # board.rs の STACK_LEN


def build(tree):
    """ビルドして、できた ELF の中身を返す。"""
    cargo_home = os.environ.get("CARGO_HOME", pathlib.Path.home() / ".cargo")
    # パニックの位置として埋め込まれるパスの長さで、大きさが変わらないようにする
    remap = [f"--remap-path-prefix={tree}=/umbra", f"--remap-path-prefix={cargo_home}=/cargo"]
    target = tree / "target/size"
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--quiet", "--bin", "umbra"],
        cwd=tree / FIRMWARE,
        env=os.environ
        | {"CARGO_ENCODED_RUSTFLAGS": "\x1f".join(remap), "CARGO_TARGET_DIR": str(target)},
        check=True,
    )
    return (target / "thumbv8m.main-none-eabihf/release/umbra").read_bytes()


def sections(elf):
    assert elf[:6] == b"\x7fELF\x01\x01", "32 ビットのリトルエンディアンの ELF ではない"
    start, (size, count) = struct.unpack_from("<I", elf, 32)[0], struct.unpack_from("<HH", elf, 46)
    return [struct.unpack_from("<10I", elf, start + i * size) for i in range(count)]


def usage(elf):
    """Flash と静的な RAM の使用量。"""
    flash = ram = 0
    for _, kind, flags, address, _, size, *_ in sections(elf):
        if not flags & 2:  # SHF_ALLOC
            continue
        if kind != 8:  # SHT_NOBITS
            flash += size
        if address >= 0x2000_0000:
            ram += size
    return flash, ram


def radio_firmware(elf):
    """無線チップ用のファームウェアの大きさ。"""
    table = sections(elf)
    total = 0
    for _, kind, _, _, offset, size, link, *_ in table:
        if kind != 2:  # SHT_SYMTAB
            continue
        names = table[link][4]
        for at in range(offset, offset + size, 16):
            name, _, length = struct.unpack_from("<III", elf, at)
            text = elf[names + name : elf.index(b"\0", names + name)].decode()
            if any(symbol in text for symbol in RADIO):
                total += length
    return total


def measure(tree):
    """(項目, Flash, 静的な RAM) の並び。最後が合計。"""
    elf = build(tree)
    flash, ram = usage(elf)
    font = (tree / "crates/umbra-draw/fonts/shinonome16.umf").stat().st_size
    radio = radio_firmware(elf)
    return [
        ("プログラム", flash - font - radio, ram),
        ("フォント", font, 0),
        ("無線チップ用のファームウェア", radio, 0),
        ("**合計**", flash, ram),
    ]


def kib(size):
    return f"{size / KIB:.1f}"


def report(rows, base):
    old = {name: sizes for name, *sizes in base or []}
    diff = " 変化 (バイト) |" if base else ""
    print("## Flash と RAM の使用量\n")
    print(f"| 項目 | Flash (KiB) |{diff} 静的な RAM (KiB) |{diff}")
    print("| --- | ---: |" + " ---: |" * (3 if base else 1))
    for name, *sizes in rows:
        line = f"| {name} |"
        for now, before in zip(sizes, old.get(name, [0, 0])):
            change = now - before
            line += f" {kib(now)} |" + (f" {f'{change:+,}' if change else '0'} |" if base else "")
        print(line)

    _, flash, ram = rows[-1]
    print(f"\nプログラムに割り当てた Flash の残りは {kib(PROGRAM - flash)} KiB、ヒープに使える RAM は {kib(RAM - STACK - ram)} KiB。")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=pathlib.Path)
    base = parser.parse_args().base
    report(measure(ROOT), base and measure(base.resolve()))


if __name__ == "__main__":
    main()
