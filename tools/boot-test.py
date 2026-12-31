#!/usr/bin/env python3
"""PicoCalc に書き込む UF2 が、画面や無線を初期化するところまで進めるかを、PC で確かめる。

使い方: tools/boot-test.py <UF2> <ELF> ...   (pip install unicorn==2.1.4)

メモリの配置を誤ったプログラムは、ビルドも書き込みもできるのに起動しない。そこで次の 2 つを調べる。

1. Boot ROM が読む印と、プログラムの各部分の番地が正しいか。
2. Cortex-M33 の命令を実際に動かして、静的な変数、ヒープ、スタックを用意し終えるか。Flash への書き込みなど、
   実機で止まる操作をしたら失敗にする。RP2350 の周辺回路はまねないので、最初に触ったところで終える。
"""

import pathlib
import struct
import sys

import unicorn
from unicorn import arm_const as arm

FLASH, PROGRAM_END, FLASH_END = 0x1000_0000, 0x1020_0000, 0x1040_0000
RAM, RAM_END = 0x2000_0000, 0x2008_0000
# board.rs の STACK_LEN。ヒープはこの手前までで、変換辞書の作業と本文に 256KB は要る
STACK_LEN, MIN_HEAP = 48 * 1024, 256 * 1024
UNUSED_STACK = 0x5AC5_5AC5
PERIPHERALS, PERIPHERALS_END = 0x4000_0000, 0x5060_0000
PSM, PSM_END = 0x4001_8000, 0x4001_C000
SIO, SIO_SPINLOCKS, SIO_SPINLOCKS_END = 0xD000_0000, 0xD000_0100, 0xD000_0180
MAX_INSTRUCTIONS = 20_000_000


def check(ok, message):
    if not ok:
        raise AssertionError(message)


def read_uf2(data):
    """書き込んだ後の Flash の内容。"""
    flash = bytearray(b"\xff" * (FLASH_END - FLASH))
    for at in range(0, len(data), 512):
        first, second, _, address, size, _, _, family = struct.unpack_from("<8I", data, at)
        check((first, second) == (0x0A32_4655, 0x9E5D_5157), "UF2 の形になっていない")
        # RP2350-E10 対策のブロックは、内容に意味がない
        if family == 0xE48B_FF59:
            check(FLASH <= address <= FLASH_END - size, f"Flash の外に書く: {address:#x}")
            flash[address - FLASH : address - FLASH + size] = data[at + 32 : at + 32 + size]
    return flash


class Elf:
    def __init__(self, data):
        start, (size, count) = struct.unpack_from("<I", data, 32)[0], struct.unpack_from("<HH", data, 46)
        table = [struct.unpack_from("<10I", data, start + i * size) for i in range(count)]
        # (番地, 長さ, 書き込めるか)。メモリに置かないものは除く
        self.sections = [(s[3], s[5], s[2] & 1) for s in table if s[2] & 2 and s[5]]
        self.symbols = {}
        for section in table:
            if section[1] != 2:  # SHT_SYMTAB
                continue
            names = table[section[6]][4]
            for at in range(section[4], section[4] + section[5], 16):
                name, value = struct.unpack_from("<II", data, at)
                name = data[names + name : data.index(b"\0", names + name)].decode()
                self.symbols[name] = value


def check_layout(flash, elf):
    # Boot ROM は、先頭の 4KB からこの印を探す
    at = flash.find(struct.pack("<I", 0xFFFF_DED3), 0, 4096)
    check(at >= 0 and at % 4 == 0, "Boot ROM が探す印が、先頭の 4KB にない")
    kind, words, flags = struct.unpack_from("<BBH", flash, at + 4)
    # ARM のコア用で、セキュアな状態で動く RP2350 のプログラム
    check((kind, words, flags) == (0x42, 1, 0x1021), "Boot ROM の印が、RP2350 の ARM 用ではない")

    stack, reset = struct.unpack_from("<II", flash)
    check(stack == RAM_END, f"スタックの始まりが RAM の終わりではない: {stack:#x}")
    check(reset & 1 and FLASH < reset < PROGRAM_END, f"起動する番地がプログラムの中にない: {reset:#x}")

    used = RAM
    for address, size, writable in sorted(elf.sections):
        end = address + size
        if writable:
            check(RAM <= address and end <= RAM_END, f"変数が RAM の外にある: {address:#x}")
        in_flash = FLASH <= address and end <= PROGRAM_END
        check(in_flash or RAM <= address and end <= RAM_END, f"メモリのない番地に置いている: {address:#x}")
        if address >= RAM:
            check(address >= used, f"変数が重なっている: {address:#x}")
            used = end
    heap, heap_end = elf.symbols["__sheap"], RAM_END - STACK_LEN
    check(used <= heap <= heap_end, f"ヒープが、変数の後ろから始まっていない: {heap:#x}")
    check(heap_end - heap >= MIN_HEAP, f"ヒープが {(heap_end - heap) // 1024}KB しかない")
    return heap_end - heap


def boot(flash):
    """周辺回路に触るまで動かす。"""
    cpu = unicorn.Uc(unicorn.UC_ARCH_ARM, unicorn.UC_MODE_THUMB | unicorn.UC_MODE_MCLASS)
    cpu.ctl_set_cpu_model(arm.UC_CPU_ARM_CORTEX_M33)
    cpu.mem_map(FLASH, len(flash), unicorn.UC_PROT_READ | unicorn.UC_PROT_EXEC)
    cpu.mem_write(FLASH, bytes(flash))
    cpu.mem_map(RAM, RAM_END - RAM)
    # 電源を入れた直後の RAM には、何が入っているか分からない
    cpu.mem_write(RAM, b"\xa5" * (RAM_END - RAM))
    cpu.mem_map(PERIPHERALS, PERIPHERALS_END - PERIPHERALS)
    cpu.mem_map(SIO, 0x4_0000)
    cpu.mem_map(0xE000_0000, 0x10_0000)
    problem = []
    reached = []

    def touch(cpu, access, address, size, value, _):
        # embassy-rp が、変数を用意する前に 2 つ目のコアを止める
        if PSM <= address < PSM_END:
            return
        reached.append((address, cpu.reg_read(arm.UC_ARM_REG_PC)))
        cpu.emu_stop()

    def fault(cpu, access, address, size, value, _):
        name = "書き込み" if access in (unicorn.UC_MEM_WRITE_UNMAPPED, unicorn.UC_MEM_WRITE_PROT) else "読み出し"
        problem.append(f"{address:#x} への{name}で止まる (命令の番地 {cpu.reg_read(arm.UC_ARM_REG_PC):#x})")
        return False

    def interrupt(cpu, number, _):
        problem.append(f"例外 {number} で止まる (命令の番地 {cpu.reg_read(arm.UC_ARM_REG_PC):#x})")
        cpu.emu_stop()

    def spinlock(cpu, access, address, size, value, _):
        # 0 でなければ、ロックを取れたという意味
        cpu.mem_write(address, struct.pack("<I", 1))

    memory = unicorn.UC_HOOK_MEM_READ | unicorn.UC_HOOK_MEM_WRITE
    cpu.hook_add(memory, touch, begin=PERIPHERALS, end=PERIPHERALS_END - 1)
    cpu.hook_add(unicorn.UC_HOOK_MEM_READ, spinlock, begin=SIO_SPINLOCKS, end=SIO_SPINLOCKS_END - 1)
    cpu.hook_add(unicorn.UC_HOOK_MEM_INVALID, fault)
    cpu.hook_add(unicorn.UC_HOOK_INTR, interrupt)
    stack, reset = struct.unpack_from("<II", flash)
    cpu.reg_write(arm.UC_ARM_REG_SP, stack)
    try:
        cpu.emu_start(reset | 1, 0, count=MAX_INSTRUCTIONS)
    except unicorn.UcError as e:
        problem.append(str(e))
    check(not problem, problem[0] if problem else "")
    check(reached, "周辺回路に触るところまで進まない")
    # init_memory が最後に書く印。ここまで来ていれば、ヒープも用意できている
    mark = struct.unpack("<I", cpu.mem_read(RAM_END - STACK_LEN, 4))[0]
    check(mark == UNUSED_STACK, "メモリを用意する前に、周辺回路に触った")
    return reached[0]


def main():
    paths = [pathlib.Path(path) for path in sys.argv[1:]]
    if not paths or len(paths) % 2:
        sys.exit(__doc__)
    for uf2, elf in zip(paths[::2], paths[1::2]):
        flash = read_uf2(uf2.read_bytes())
        try:
            heap = check_layout(flash, Elf(elf.read_bytes()))
            address, _ = boot(flash)
        except AssertionError as e:
            sys.exit(f"{uf2}: 起動しない: {e}")
        print(f"{uf2}: 周辺回路 ({address:#x}) の初期化まで進む。ヒープ {heap // 1024}KB")


if __name__ == "__main__":
    main()
