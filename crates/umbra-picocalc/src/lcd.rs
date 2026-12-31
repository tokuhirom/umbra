//! 画面 (ILI9488 と、その互換の ST7365P) の命令。

pub struct Command {
    pub code: u8,
    pub args: &'static [u8],
    /// 次の命令まで待つミリ秒。
    pub wait_ms: u32,
}

const fn command(code: u8, args: &'static [u8]) -> Command {
    Command { code, args, wait_ms: 0 }
}

pub const COLUMNS: u8 = 0x2a;
pub const ROWS: u8 = 0x2b;
pub const WRITE: u8 = 0x2c;

/// リセットしたあとに送る命令。
///
/// KotoOS が Pico 2 W と PicoCalc で表示を確かめた値 (MIT、Copyright (c) 2026 Siska-Tech Lab.)。
/// 画素は 1 色 1 バイトの 3 バイトで送る。SPI では、2 バイトの形式を受け付けない個体があるため。
/// <https://github.com/siska-tech/KotoOS/blob/a4bf729d19d7aa15c607a362f95e1df0615b7922/src/koto-pico/src/lcd.rs>
#[rustfmt::skip]
pub const INIT: &[Command] = &[
    command(0xe0, &[0x00, 0x03, 0x09, 0x08, 0x16, 0x0a, 0x3f, 0x78, 0x4c, 0x09, 0x0a, 0x08, 0x16, 0x1a, 0x0f]),
    command(0xe1, &[0x00, 0x16, 0x19, 0x03, 0x0f, 0x05, 0x32, 0x45, 0x46, 0x04, 0x0e, 0x0d, 0x35, 0x37, 0x0f]),
    command(0xc0, &[0x17, 0x15]),
    command(0xc1, &[0x41]),
    command(0xc5, &[0x00, 0x12, 0x80]),
    // 向きと色の並び
    command(0x36, &[0x48]),
    // 1 画素 3 バイト
    command(0x3a, &[0x66]),
    command(0xb0, &[0x00]),
    command(0xb1, &[0xa0]),
    // 明暗を反転する。この液晶では、これで正しい色になる
    command(0x21, &[]),
    command(0xb4, &[0x02]),
    command(0xb6, &[0x02, 0x02, 0x3b]),
    command(0xb7, &[0xc6]),
    command(0xe9, &[0x00]),
    command(0xf7, &[0xa9, 0x51, 0x2c, 0x82]),
    Command { code: 0x11, args: &[], wait_ms: 120 },
    Command { code: 0x29, args: &[], wait_ms: 120 },
];

/// 書き込む範囲を表す、[`COLUMNS`] と [`ROWS`] の引数。`len` は 1 以上。
pub fn range(from: u16, len: u16) -> [u8; 4] {
    let ([a, b], [c, d]) = (from.to_be_bytes(), (from + len - 1).to_be_bytes());
    [a, b, c, d]
}

/// RGB565 の画素を、画面に送る 3 バイトにする。
pub fn wire(pixel: u16) -> [u8; 3] {
    let (r, g, b) = ((pixel >> 11) as u8, (pixel >> 5 & 0x3f) as u8, (pixel & 0x1f) as u8);
    [r << 3 | r >> 2, g << 2, b << 3 | b >> 2]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_ranges_and_colors() {
        assert_eq!(range(256, 64), [1, 0, 1, 63]);
        assert_eq!([wire(0), wire(0xf800)], [[0; 3], [0xff, 0, 0]]);
        // 下位 2 ビットは使われない
        assert_eq!(wire(0xffff).map(|c| c >> 2), [0x3f; 3]);
    }
}
