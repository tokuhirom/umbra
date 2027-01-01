#!/usr/bin/env python3
"""PicoCalc 用のファームウェアをビルドし、書き込み、ログを見る (docs/firmware.md)。

  tools/pico.py run            Umbra をビルドして書き込み、ログを出し続ける
  tools/pico.py run --check    最初に試す確認用プログラムを書き込む
  tools/pico.py run --solo     PicoCalc に載せる前の Pico 2 W だけで試すプログラムを書き込む
  tools/pico.py run --dict F   変換辞書も書き込む (ふだんは省く。前に書いたものが残る)
  tools/pico.py log            ログだけを見る
  tools/pico.py uf2 -o F       書き込まずに UF2 を作る
  tools/pico.py where 0x...    止まった場所のソースの行を調べる

Python の標準ライブラリだけで動く。書き込みは、PC から見えるドライブに UF2 を写すだけ。
"""

import argparse
import glob
import os
import pathlib
import select
import shutil
import struct
import subprocess
import sys
import termios
import time
import tty

ROOT = pathlib.Path(__file__).resolve().parent.parent
FIRMWARE = ROOT / "firmware/pico"
TARGET = "thumbv8m.main-none-eabihf"
PORTS = "/dev/serial/by-id/usb-Umbra_PicoCalc_*"
DRIVE = pathlib.Path("/dev/disk/by-label/RP2350")

FLASH = 0x1000_0000
DICT = 0x1020_0000
# 最後の 4KB は下の absolute_block が上書きし、その前の 4KB は uf2loader から起動すると使えない
DICT_LIMIT = 0x103F_E000
PAGE = 256
MAGIC = (0x0A32_4655, 0x9E5D_5157)
MAGIC_END = 0x0AB1_6F30
FAMILY_FLAG = 0x2000
EXTENSION_FLAG = 0x8000
RP2350_ARM_S = 0xE48B_FF59
ABSOLUTE = 0xE48B_FF57
IGNORE_BLOCK = 0x9957_E304


def build(name):
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--bin", name], cwd=FIRMWARE, check=True
    )
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", FIRMWARE / "target"))
    return target / TARGET / "release" / name


def segments(elf):
    """ELF から (Flash の番地, 中身) を取り出す。"""
    if elf[:6] != b"\x7fELF\x01\x01":
        sys.exit("32 ビットの ELF ではありません")
    start = struct.unpack_from("<I", elf, 28)[0]
    size, count = struct.unpack_from("<HH", elf, 42)
    for i in range(count):
        kind, offset, _, address, length = struct.unpack_from("<5I", elf, start + i * size)
        if kind == 1 and length:
            yield address, elf[offset : offset + length]


def block(number, total, address, data, family, extension=b""):
    flags = FAMILY_FLAG | (EXTENSION_FLAG if extension else 0)
    head = struct.pack("<8I", *MAGIC, flags, address, PAGE, number, total, family)
    return head + (data.ljust(PAGE, b"\0") + extension).ljust(476, b"\0") + struct.pack("<I", MAGIC_END)


def absolute_block():
    """初期の RP2350 の不具合 (RP2350-E10) を避けるための、picotool が付けるのと同じブロック。

    Flash の区画を使っている基板 (uf2loader など) では、これがないと書き込みに失敗することがある。
    """
    return block(0, 2, 0x10FF_FF00, b"\xef" * PAGE, ABSOLUTE, struct.pack("<I", IGNORE_BLOCK))


def make_uf2(elf, dictionary):
    pages = {}
    parts = list(segments(elf.read_bytes()))
    if any(not FLASH <= a <= a + len(d) <= DICT for a, d in parts):
        sys.exit("プログラムが、割り当てた Flash の範囲に収まりません")
    if dictionary:
        words = dictionary.read_bytes()
        if words[:4] != b"UMD2":
            sys.exit(f"{dictionary} は変換辞書ではありません")
        if DICT + len(words) > DICT_LIMIT:
            sys.exit(f"変換辞書が大きすぎます (上限 {DICT_LIMIT - DICT} バイト)")
        parts.append((DICT, words))
    for address, data in parts:
        for at in range(address - address % PAGE, address + len(data), PAGE):
            page = pages.setdefault(at, bytearray(PAGE))
            begin, end = max(address, at), min(address + len(data), at + PAGE)
            page[begin - at : end - at] = data[begin - address : end - address]
    # 一部だけのセクタは消えたままになるので、4KB ごとに埋める
    for at in {page - page % 4096 for page in pages}:
        for page in range(at, at + 4096, PAGE):
            pages.setdefault(page, bytearray(PAGE))
    blocks = [
        block(i, len(pages), at, bytes(pages[at]), RP2350_ARM_S) for i, at in enumerate(sorted(pages))
    ]
    return absolute_block() + b"".join(blocks)


def wait_for(find, seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if found := find():
            return found
        time.sleep(0.1)
    return None


def port():
    return next(iter(glob.glob(PORTS)), None)


def explain_access(path):
    sys.exit(
        f"{path} を開けません。次を実行し、ログインし直してください:\n"
        "  sudo usermod -aG dialout $USER"
    )


def touch(path):
    """1200 bps で開いて閉じる。保存してから書き込みモードで再起動する。"""
    try:
        fd = os.open(path, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    except PermissionError:
        explain_access(path)
    try:
        settings = termios.tcgetattr(fd)
        settings[2] |= termios.HUPCL | termios.CLOCAL
        settings[4] = settings[5] = termios.B1200
        termios.tcsetattr(fd, termios.TCSANOW, settings)
    finally:
        os.close(fd)


def mounted(device):
    """`device` をつないである場所。"""
    real = os.path.realpath(device)
    for line in pathlib.Path("/proc/self/mounts").read_text().splitlines():
        source, place = line.split()[:2]
        if source == real:
            return pathlib.Path(place.encode().decode("unicode_escape"))
    return None


def find_drive():
    if not DRIVE.exists() and (path := port()):
        print("保存して書き込みモードに入れています")
        touch(path)
        # 切れてから現れるまでの間があるので、USB のシリアルがまだ見えるなら断られている
        if not wait_for(DRIVE.exists, 15) and port():
            sys.exit("PicoCalc が書き込みモードに入りません。文章を保存できていないようです。画面を確かめてください")
    if not DRIVE.exists():
        print(
            "PicoCalc が見つかりません。Pico の USB (本体の USB-C ではないほう) をつなぎ、\n"
            "メニューで b を押すか、BOOTSEL を押しながら電源を入れてください。待っています"
        )
        while not DRIVE.exists():
            time.sleep(0.2)
    # デスクトップが自動でつなぐのを少し待つ
    if place := wait_for(lambda: mounted(DRIVE), 2):
        return place
    subprocess.run(["udisksctl", "mount", "-b", str(DRIVE)], stdout=subprocess.DEVNULL)
    return wait_for(lambda: mounted(DRIVE), 5) or sys.exit(f"{DRIVE} をマウントできません")


def flash(uf2):
    place = find_drive()
    print(f"{len(uf2) // 1024 // 2} KB を {place} に書き込んでいます")
    try:
        with open(place / "umbra.uf2", "wb") as file:
            file.write(uf2)
            file.flush()
            os.fsync(file.fileno())
    except OSError:
        # 最後のブロックを受け取るとすぐに再起動するので、終わりの処理は失敗してもよい
        pass
    if not wait_for(lambda: not DRIVE.exists(), 60):
        sys.exit("書き込みが終わりません。USB をつなぎ直してください")
    print("書き込みました")


def send_keys(fd):
    """押したキーを Pico に送る。受け取るのは単体の確認用だけ。もう入力がなければ偽を返す。"""
    keys = os.read(sys.stdin.fileno(), 64)
    for key in keys:
        os.write(fd, bytes([key]))
        # 1 つずつ届くようにする
        time.sleep(0.02)
    return bool(keys)


def show_log():
    """Enter を押さなくてもキーを送れるようにして、ログを出す。"""
    if not sys.stdin.isatty():
        return follow_log([])
    before = termios.tcgetattr(sys.stdin)
    try:
        tty.setcbreak(sys.stdin)
        follow_log([sys.stdin])
    finally:
        termios.tcsetattr(sys.stdin, termios.TCSADRAIN, before)


def follow_log(keyboard):
    """つながっている間ログを出す。切れたら、またつながるのを待つ。"""
    print("ログを出します (Ctrl+C で終わる)")
    while True:
        path = wait_for(port, 3600)
        if not path:
            return
        try:
            fd = os.open(path, os.O_RDWR | os.O_NOCTTY)
        except PermissionError:
            # つながった直後は、権限がまだ付いていないことがある
            time.sleep(1)
            if not os.path.exists(path) or os.access(path, os.R_OK | os.W_OK):
                continue
            explain_access(path)
        except OSError:
            time.sleep(0.2)
            continue
        try:
            settings = termios.tcgetattr(fd)
            settings[0] = settings[1] = settings[3] = 0
            settings[4] = settings[5] = termios.B115200
            termios.tcsetattr(fd, termios.TCSANOW, settings)
            while True:
                ready = select.select([fd, *keyboard], [], [])[0]
                if keyboard and keyboard[0] in ready and not send_keys(fd):
                    keyboard = []
                if fd not in ready:
                    continue
                if not (data := os.read(fd, 4096)):
                    break
                sys.stdout.buffer.write(data.replace(b"\r\n", b"\n"))
                sys.stdout.buffer.flush()
        except (OSError, termios.error):
            pass
        finally:
            os.close(fd)
        print("(切れました。つながるのを待っています)")


def where(elf, address):
    tools = ["llvm-addr2line", "arm-none-eabi-addr2line", "addr2line"]
    tool = next(filter(shutil.which, tools), None)
    if not tool:
        sys.exit("addr2line がありません。sudo apt install llvm などで入れてください")
    subprocess.run([tool, "-e", str(elf), "-fiaC", address], check=True)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ["run", "uf2", "where"]:
        command = commands.add_parser(name)
        which = command.add_mutually_exclusive_group()
        which.add_argument(
            "--check", dest="program", action="store_const", const="check", help="確認用プログラム"
        )
        which.add_argument(
            "--solo", dest="program", action="store_const", const="solo", help="Pico 2 W 単体の確認用"
        )
        command.set_defaults(program="umbra")
        command.add_argument("--elf", type=pathlib.Path, help="ビルドせずに、これを使う")
        if name == "where":
            command.add_argument("address")
        else:
            command.add_argument("--dict", type=pathlib.Path, help="変換辞書 (.umd)")
        if name == "uf2":
            command.add_argument("-o", "--output", type=pathlib.Path, required=True)
        if name == "run":
            command.add_argument("--no-log", action="store_true", help="書き込んだら終わる")
    commands.add_parser("log")
    args = parser.parse_args()

    if args.command == "log":
        return show_log()
    elf = args.elf or build(args.program)
    if args.command == "where":
        return where(elf, args.address)
    uf2 = make_uf2(elf, args.dict)
    if args.command == "uf2":
        args.output.write_bytes(uf2)
    else:
        flash(uf2)
        if not args.no_log:
            show_log()


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        print()
