/* Pico 2 W: Flash 4MB、SRAM 512KB (残り 8KB の SRAM8、9 は使っていない) */
MEMORY {
    FLASH : ORIGIN = 0x10000000, LENGTH = 2M
    /* 辞書はファームウェアと別の領域に置き、ここでは大きさに数えない */
    DICT : ORIGIN = 0x10200000, LENGTH = 2M
    RAM : ORIGIN = 0x20000000, LENGTH = 512K
}

_dict_start = ORIGIN(DICT);

/* Boot ROM が読む印。先頭の 4KB に要る */
SECTIONS {
    .start_block : ALIGN(4) {
        __start_block_addr = .;
        KEEP(*(.start_block));
        KEEP(*(.boot_info));
    } > FLASH
} INSERT AFTER .vector_table;

_stext = ADDR(.start_block) + SIZEOF(.start_block);

SECTIONS {
    .end_block : ALIGN(4) {
        __end_block_addr = .;
        KEEP(*(.end_block));
    } > FLASH
} INSERT AFTER .uninit;

PROVIDE(start_to_end = __end_block_addr - __start_block_addr);
PROVIDE(end_to_start = __start_block_addr - __end_block_addr);
